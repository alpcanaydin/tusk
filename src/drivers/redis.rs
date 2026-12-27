//! Redis: each database index is a schema (`db0` …) and each key is a
//! table, laid out by its type: a hash as field / value rows, a list as
//! index / value, a set as members, a sorted set as member / score, a
//! stream as id / fields, a string as one value. The sidebar folds keys on
//! `:`; the editor runs Redis commands (`GET k`, `HGETALL h`, …).

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use redis::aio::ConnectionManager;
use serde_json::Value;
use tokio::sync::Mutex;

use super::{Db, Driver, Fut, GridOp, WindowReq};
use crate::db::{
    self, DbResult, FilterTerm, GridColumnMeta, ObjectTree, SavedConnection, Stmt, WhereClause,
};
use crate::engine::Engine;
use crate::filter::FilterOp;
use crate::objects::{ObjKind, Script};

/// SCAN calls per sidebar page: a rare pattern on a big database returns
/// what it found by then (Load more goes on from the cursor).
const SCAN_STEPS: usize = 50;
/// "Load all" stops here.
// ponytail: the sidebar renders a plain (non-virtual) list; virtualize it before raising this.
const ALL_CAP: usize = 100_000;
/// Rows read from one key.
// ponytail: the whole key is read, then filtered / sorted / paged in memory; HSCAN / LRANGE windows if huge keys matter.
const ROW_CAP: usize = 100_000;
/// Marks list items being deleted: LSET each, then one LREM, so the
/// indexes of the other deletes hold.
const TOMBSTONE: &str = "__ramen_deleted__";

pub struct Redis {
    info: redis::ConnectionInfo,
    default_db: i64,
    conns: Arc<Mutex<HashMap<i64, ConnectionManager>>>,
}

pub async fn connect(
    conn: &SavedConnection,
    host: String,
    port: u16,
    password: String,
) -> DbResult<Db> {
    let default_db: i64 = conn
        .database
        .trim()
        .trim_start_matches("db")
        .parse()
        .unwrap_or(0);
    let info = redis::ConnectionInfo {
        addr: redis::ConnectionAddr::Tcp(host, port),
        redis: redis::RedisConnectionInfo {
            db: 0,
            username: Some(conn.user.clone()).filter(|u| !u.is_empty()),
            password: Some(password).filter(|p| !p.is_empty()),
            ..Default::default()
        },
    };
    let r = Redis {
        info,
        default_db,
        conns: Default::default(),
    };
    r.conn(default_db).await?;
    Ok(Db::new(r))
}

fn err(e: redis::RedisError) -> String {
    e.to_string()
}

fn db_index(schema: &str) -> i64 {
    schema.trim_start_matches("db").parse().unwrap_or(0)
}

/// A reply as JSON.
fn json_of(v: redis::Value) -> Value {
    use redis::Value as R;
    match v {
        R::Nil => Value::Null,
        R::Int(n) => n.into(),
        R::BulkString(b) => match String::from_utf8(b) {
            Ok(s) => Value::String(s),
            Err(e) => super::hex(e.as_bytes()),
        },
        R::SimpleString(s) => Value::String(s),
        R::Okay => Value::String("OK".into()),
        R::Array(a) | R::Set(a) => Value::Array(a.into_iter().map(json_of).collect()),
        R::Map(m) => Value::Object(
            m.into_iter()
                .map(|(k, v)| {
                    let k = match json_of(k) {
                        Value::String(s) => s,
                        o => o.to_string(),
                    };
                    (k, json_of(v))
                })
                .collect(),
        ),
        R::Double(f) => Value::from(f),
        R::Boolean(b) => Value::Bool(b),
        R::VerbatimString { text, .. } => Value::String(text),
        R::BigNumber(n) => Value::String(n.to_string()),
        R::Attribute { data, .. } => json_of(*data),
        R::Push { data, .. } => Value::Array(data.into_iter().map(json_of).collect()),
        R::ServerError(e) => Value::String(format!("{e:?}")),
    }
}

/// `SET k "a b"` → ["SET", "k", "a b"] (double / single quotes, backslash escapes).
pub fn split_command(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', Some('"')) => {
                if let Some(n) = chars.next() {
                    cur.push(match n {
                        'n' => '\n',
                        't' => '\t',
                        o => o,
                    });
                }
            }
            (q, Some(open)) if q == open => quote = None,
            (c, Some(_)) => cur.push(c),
            ('"' | '\'', None) => {
                quote = Some(c);
                any = true;
            }
            (c, None) if c.is_whitespace() => {
                if !cur.is_empty() || any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (c, None) => cur.push(c),
        }
    }
    if !cur.is_empty() || any {
        out.push(cur);
    }
    out
}

/// `CLIENT LIST` lines (`id=3 addr=… cmd=get`) as rows, id first.
pub fn parse_client_list(text: &str) -> Vec<Value> {
    const SHOWN: &[&str] = &[
        "id", "addr", "name", "user", "db", "age", "idle", "cmd", "flags",
    ];
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let fields: HashMap<&str, &str> =
                l.split(' ').filter_map(|kv| kv.split_once('=')).collect();
            Value::Object(
                SHOWN
                    .iter()
                    .map(|k| {
                        let v = fields.get(k).copied().unwrap_or("");
                        let v = v
                            .parse::<i64>()
                            .map(Value::from)
                            .unwrap_or_else(|_| Value::String(v.to_string()));
                        (k.to_string(), v)
                    })
                    .collect(),
            )
        })
        .collect()
}

/// A key as one `split_command` argument (quoted only when it must be).
fn quote_arg(s: &str) -> String {
    if !s.is_empty() && !s.contains(|c: char| c.is_whitespace() || "\"'\\".contains(c)) {
        return s.to_string();
    }
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A cell as plain text (strings unquoted, null empty).
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        o => o.to_string(),
    }
}

fn items(v: Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a,
        Value::Null => Vec::new(),
        o => vec![o],
    }
}

/// `[k, v, k, v]` (RESP2), `[[k, v], …]` or a map (RESP3) as pairs.
fn pairs(v: Value) -> Vec<(Value, Value)> {
    if let Value::Object(m) = v {
        return m.into_iter().map(|(k, v)| (Value::String(k), v)).collect();
    }
    let a = items(v);
    if a.first()
        .is_some_and(|x| x.as_array().is_some_and(|p| p.len() == 2))
    {
        return a
            .into_iter()
            .filter_map(|p| {
                let mut p = items(p).into_iter();
                Some((p.next()?, p.next()?))
            })
            .collect();
    }
    let mut it = a.into_iter();
    let mut out = Vec::new();
    while let (Some(k), Some(v)) = (it.next(), it.next()) {
        out.push((k, v));
    }
    out
}

/// A key's columns (name, type, primary) by its Redis type.
fn layout(ty: &str) -> &'static [(&'static str, &'static str, bool)] {
    match ty {
        "hash" => &[("field", "text", true), ("value", "text", false)],
        "list" => &[("index", "bigint", true), ("value", "text", false)],
        "set" => &[("member", "text", true)],
        "zset" => &[("member", "text", true), ("score", "double", false)],
        "stream" => &[("id", "text", true), ("fields", "json", false)],
        _ => &[("value", "text", true)],
    }
}

/// The type a new key gets from the columns a grid insert names (its old
/// items were all deleted, so the key is gone).
fn type_of_columns(values: &[(String, Option<String>)]) -> &'static str {
    let has = |c: &str| values.iter().any(|(n, _)| n == c);
    if has("fields") {
        "stream"
    } else if has("field") {
        "hash"
    } else if has("score") {
        "zset"
    } else if has("member") {
        "set"
    } else if has("index") {
        "list"
    } else {
        "string"
    }
}

fn columns(ty: &str) -> Vec<GridColumnMeta> {
    layout(ty)
        .iter()
        .map(|&(name, ty, pk)| GridColumnMeta {
            name: name.into(),
            pg_type: super::short_type(ty),
            sql_type: ty.into(),
            nullable: !pk,
            default: None,
            comment: None,
            is_pk: pk,
            foreign_key: None,
            enum_values: Vec::new(),
        })
        .collect()
}

/// The filter bar's terms on one row (the grid sends them as data).
fn keep(row: &Value, terms: &[FilterTerm]) -> bool {
    terms.iter().all(|t| {
        let cell = row.get(&t.column).map(text).unwrap_or_default();
        let num = |s: &str| s.trim().parse::<f64>().ok();
        let cmp =
            |f: fn(f64, f64) -> bool| num(&cell).zip(num(&t.value)).is_some_and(|(a, b)| f(a, b));
        let lower = cell.to_lowercase();
        let list = || crate::filter::split_list(&t.value);
        match t.op {
            FilterOp::Eq => cell == t.value,
            FilterOp::Ne => cell != t.value,
            FilterOp::Lt => cmp(|a, b| a < b),
            FilterOp::Gt => cmp(|a, b| a > b),
            FilterOp::Le => cmp(|a, b| a <= b),
            FilterOp::Ge => cmp(|a, b| a >= b),
            FilterOp::In => list().contains(&cell),
            FilterOp::NotIn => !list().contains(&cell),
            FilterOp::IsNull => cell.is_empty(),
            FilterOp::IsNotNull => !cell.is_empty(),
            FilterOp::Between => match list().as_slice() {
                [lo, hi] => num(&cell)
                    .zip(num(lo).zip(num(hi)))
                    .is_some_and(|(c, (l, h))| l <= c && c <= h),
                _ => true,
            },
            // ponytail: LIKE as "contains" (inner % / _ aren't globs here).
            FilterOp::Like | FilterOp::ILike | FilterOp::Contains => {
                lower.contains(&t.value.trim_matches('%').to_lowercase())
            }
            FilterOp::NotContains => !lower.contains(&t.value.to_lowercase()),
            FilterOp::HasPrefix => cell.starts_with(&t.value),
            FilterOp::HasSuffix => cell.ends_with(&t.value),
        }
    })
}

/// Sort rows by the grid's `ORDER BY "col" [ASC|DESC]` (numbers as numbers).
fn sort(rows: &mut [Value], order: Option<&str>) {
    let Some(o) = order else { return };
    let o = o.trim().trim_start_matches("ORDER BY").trim();
    let desc = o.ends_with(" DESC");
    let col = o
        .trim_end_matches(" DESC")
        .trim_end_matches(" ASC")
        .trim()
        .trim_matches('"')
        .replace("\"\"", "\"");
    rows.sort_by(|a, b| {
        let (x, y) = (&a[&col], &b[&col]);
        let ord = match (x.as_f64(), y.as_f64()) {
            (Some(p), Some(q)) => p.partial_cmp(&q).unwrap_or(Ordering::Equal),
            _ => text(x).cmp(&text(y)),
        };
        if desc { ord.reverse() } else { ord }
    });
}

/// The pair value of `col` in a grid statement's column list.
fn pick(pairs: &[(String, Option<String>)], col: &str) -> Option<String> {
    pairs
        .iter()
        .find(|(c, _)| c == col)
        .and_then(|(_, v)| v.clone())
}

impl Redis {
    async fn conn(&self, index: i64) -> DbResult<ConnectionManager> {
        let mut map = self.conns.lock().await;
        if let Some(c) = map.get(&index) {
            return Ok(c.clone());
        }
        let mut info = self.info.clone();
        info.redis.db = index;
        let client = redis::Client::open(info).map_err(err)?;
        let c =
            db::run_db(async move { ConnectionManager::new(client).await.map_err(err) }).await?;
        map.insert(index, c.clone());
        Ok(c)
    }

    async fn command(&self, index: i64, args: Vec<String>) -> DbResult<redis::Value> {
        let mut c = self.conn(index).await?;
        let label = args.join(" ");
        db::run_logged(label, crate::console::Source::Data, async move {
            let mut cmd = redis::cmd(&args[0]);
            for a in &args[1..] {
                cmd.arg(a);
            }
            cmd.query_async::<redis::Value>(&mut c).await.map_err(err)
        })
        .await
    }

    async fn run(&self, index: i64, args: &[&str]) -> DbResult<Value> {
        let args = args.iter().map(|s| s.to_string()).collect();
        Ok(json_of(self.command(index, args).await?))
    }

    async fn key_type(&self, index: i64, key: &str) -> DbResult<String> {
        Ok(text(&self.run(index, &["TYPE", key]).await?))
    }

    /// A page of keys from SCAN `cursor` matching `pattern` (sorted, with
    /// their types) and the cursor to go on from (0: done). A page is
    /// [`crate::settings`]' keys-per-page, or up to [`ALL_CAP`] with `all`.
    async fn scan(
        &self,
        index: i64,
        cursor: u64,
        pattern: &str,
        all: bool,
    ) -> DbResult<(Vec<(String, String)>, u64)> {
        let mut c = self.conn(index).await?;
        let page = if all {
            ALL_CAP
        } else {
            crate::settings::get().redis_keys_per_page as usize
        };
        let pattern = if pattern.is_empty() { "*" } else { pattern }.to_string();
        db::run_logged(
            format!("SCAN {cursor} MATCH {pattern} + TYPE"),
            crate::console::Source::Meta,
            async move {
                let mut keys = Vec::new();
                let mut cursor = cursor;
                for step in 1.. {
                    let (next, batch): (u64, Vec<String>) = redis::cmd("SCAN")
                        .arg(cursor)
                        .arg("MATCH")
                        .arg(&pattern)
                        .arg("COUNT")
                        .arg(1000)
                        .query_async(&mut c)
                        .await
                        .map_err(err)?;
                    keys.extend(batch);
                    cursor = next;
                    if cursor == 0 || keys.len() >= page || (!all && step >= SCAN_STEPS) {
                        break;
                    }
                }
                keys.sort();
                keys.dedup();
                if keys.is_empty() {
                    return Ok((Vec::new(), cursor));
                }
                let mut p = redis::pipe();
                for k in &keys {
                    p.cmd("TYPE").arg(k);
                }
                let types: Vec<String> = p.query_async(&mut c).await.map_err(err)?;
                Ok((keys.into_iter().zip(types).collect(), cursor))
            },
        )
        .await
    }

    /// A key's type and its rows in [`layout`] order.
    async fn rows(&self, index: i64, key: &str) -> DbResult<(String, Vec<Value>)> {
        let ty = self.key_type(index, key).await?;
        let (cap, last) = (ROW_CAP.to_string(), (ROW_CAP - 1).to_string());
        let args: &[&str] = match ty.as_str() {
            "string" => &["GET", key],
            "hash" => &["HGETALL", key],
            "list" => &["LRANGE", key, "0", &last],
            "set" => &["SMEMBERS", key],
            "zset" => &["ZRANGE", key, "0", &last, "WITHSCORES"],
            "stream" => &["XRANGE", key, "-", "+", "COUNT", &cap],
            _ => return Ok((ty, Vec::new())),
        };
        let v = self.run(index, args).await?;
        let names = layout(&ty);
        let row = |vals: Vec<Value>| {
            Value::Object(
                names
                    .iter()
                    .map(|(n, _, _)| n.to_string())
                    .zip(vals)
                    .collect(),
            )
        };
        let rows = match ty.as_str() {
            "string" => vec![row(vec![v])],
            "list" => items(v)
                .into_iter()
                .enumerate()
                .map(|(i, x)| row(vec![i.into(), x]))
                .collect(),
            "set" => items(v)
                .into_iter()
                .take(ROW_CAP)
                .map(|x| row(vec![x]))
                .collect(),
            "zset" => pairs(v)
                .into_iter()
                .map(|(m, s)| {
                    let s = text(&s).parse::<f64>().map(Value::from).unwrap_or(s);
                    row(vec![m, s])
                })
                .collect(),
            "stream" => items(v)
                .into_iter()
                .map(|e| {
                    let mut e = items(e).into_iter();
                    let id = e.next().unwrap_or(Value::Null);
                    let fields = pairs(e.next().unwrap_or(Value::Null))
                        .into_iter()
                        .map(|(k, v)| (text(&k), v))
                        .collect();
                    row(vec![id, Value::Object(fields)])
                })
                .collect(),
            _ => pairs(v)
                .into_iter()
                .take(ROW_CAP)
                .map(|(f, x)| row(vec![f, x]))
                .collect(),
        };
        Ok((ty, rows))
    }

    /// One grid edit as commands on the key's own type. True when it left
    /// a list tombstone to remove afterwards.
    async fn edit(&self, index: i64, key: &str, op: GridOp) -> DbResult<bool> {
        let ty = self.key_type(index, key).await?;
        match op {
            GridOp::Delete { key: pk, .. } => {
                let id = |c: &str| pick(&pk, c).ok_or_else(|| format!("no {c}"));
                match ty.as_str() {
                    "hash" => self.run(index, &["HDEL", key, &id("field")?]).await?,
                    "set" => self.run(index, &["SREM", key, &id("member")?]).await?,
                    "zset" => self.run(index, &["ZREM", key, &id("member")?]).await?,
                    "stream" => self.run(index, &["XDEL", key, &id("id")?]).await?,
                    "list" => {
                        self.run(index, &["LSET", key, &id("index")?, TOMBSTONE])
                            .await?;
                        return Ok(true);
                    }
                    _ => self.run(index, &["DEL", key]).await?,
                };
            }
            GridOp::Insert { values, .. } => {
                let v = |c: &str| pick(&values, c).unwrap_or_default();
                let ty = if ty == "none" {
                    type_of_columns(&values)
                } else {
                    ty.as_str()
                };
                match ty {
                    "hash" => {
                        self.run(index, &["HSET", key, &v("field"), &v("value")])
                            .await?
                    }
                    "list" => self.run(index, &["RPUSH", key, &v("value")]).await?,
                    "set" => self.run(index, &["SADD", key, &v("member")]).await?,
                    "zset" => {
                        let score = pick(&values, "score").unwrap_or_else(|| "0".into());
                        self.run(index, &["ZADD", key, &score, &v("member")])
                            .await?
                    }
                    "stream" => {
                        // `{"f": "v", …}` → XADD key * f v …; plain text → value <text>.
                        let mut args = vec!["XADD".to_string(), key.to_string(), "*".into()];
                        match serde_json::from_str::<Value>(&v("fields")) {
                            Ok(Value::Object(m)) if !m.is_empty() => {
                                for (f, x) in &m {
                                    args.push(f.clone());
                                    args.push(text(x));
                                }
                            }
                            _ => args.extend(["value".to_string(), v("fields")]),
                        }
                        json_of(self.command(index, args).await?)
                    }
                    _ => self.run(index, &["SET", key, &v("value")]).await?,
                };
            }
            GridOp::Update { set, key: pk, .. } => {
                let old = |c: &str| pick(&pk, c).ok_or_else(|| format!("no {c}"));
                let new = |c: &str| pick(&set, c);
                match ty.as_str() {
                    "hash" => {
                        let f = old("field")?;
                        let nf = new("field").unwrap_or_else(|| f.clone());
                        let v = match new("value") {
                            Some(v) => v,
                            None => text(&self.run(index, &["HGET", key, &f]).await?),
                        };
                        // Add before removing: a key whose only item goes
                        // is deleted, and its TTL with it.
                        self.run(index, &["HSET", key, &nf, &v]).await?;
                        if nf != f {
                            self.run(index, &["HDEL", key, &f]).await?;
                        }
                    }
                    "list" => {
                        if new("index").is_some() {
                            return Err("A list item's index can't be edited.".into());
                        }
                        if let Some(v) = new("value") {
                            self.run(index, &["LSET", key, &old("index")?, &v]).await?;
                        }
                    }
                    "set" => {
                        if let Some(n) = new("member") {
                            let m = old("member")?;
                            self.run(index, &["SADD", key, &n]).await?;
                            if n != m {
                                self.run(index, &["SREM", key, &m]).await?;
                            }
                        }
                    }
                    "zset" => {
                        let m = old("member")?;
                        let nm = new("member").unwrap_or_else(|| m.clone());
                        let s = match new("score") {
                            Some(s) => s,
                            None => text(&self.run(index, &["ZSCORE", key, &m]).await?),
                        };
                        self.run(index, &["ZADD", key, &s, &nm]).await?;
                        if nm != m {
                            self.run(index, &["ZREM", key, &m]).await?;
                        }
                    }
                    "stream" => return Err("Stream entries can't be edited.".into()),
                    _ => {
                        if let Some(v) = new("value") {
                            self.run(index, &["SET", key, &v, "KEEPTTL"]).await?;
                        }
                    }
                }
            }
        }
        Ok(false)
    }

    /// The sidebar's Delete / Truncate / Rename as key commands:
    /// `DROP TABLE "db0"."k"` → DEL k, `ALTER TABLE "db0"."k" RENAME TO "n"`
    /// → RENAME k n. None for anything else.
    fn ddl(&self, sql: &str) -> Option<(i64, Vec<String>)> {
        let sql = sql.trim().trim_end_matches(';').trim();
        let strip = |s: &'_ str, p: &str| -> Option<String> {
            let head = s.get(..p.len())?;
            head.eq_ignore_ascii_case(p)
                .then(|| s[p.len()..].to_string())
        };
        let target = |s: &str| -> Option<(i64, String, String)> {
            let (mut parts, rest) = super::quoted_path(s)?;
            let key = parts.pop()?;
            let index = parts.pop().map_or(self.default_db, |s| db_index(&s));
            Some((index, key, rest.trim().to_string()))
        };
        if let Some(rest) = strip(sql, "DROP TABLE ").or_else(|| strip(sql, "TRUNCATE TABLE ")) {
            let (index, key, _) = target(&rest)?;
            return Some((index, vec!["DEL".into(), key]));
        }
        let rest = strip(sql, "ALTER TABLE ")?;
        let (index, key, tail) = target(&rest)?;
        let (mut new, _) = super::quoted_path(&strip(&tail, "RENAME TO ")?)?;
        Some((index, vec!["RENAME".into(), key, new.pop()?]))
    }
}

impl Driver for Redis {
    fn engine(&self) -> Engine {
        Engine::Redis
    }
    fn default_schema(&self) -> Option<String> {
        Some(format!("db{}", self.default_db))
    }
    fn row_key(&self) -> bool {
        false
    }
    fn version(&self) -> Fut<String> {
        let this = self.clone_handle();
        Box::pin(async move {
            let v = this
                .command(this.default_db, vec!["INFO".into(), "server".into()])
                .await?;
            let text = json_of(v).as_str().unwrap_or_default().to_string();
            let ver = text
                .lines()
                .find_map(|l| l.strip_prefix("redis_version:"))
                .unwrap_or("?")
                .trim()
                .to_string();
            Ok(format!("Redis {ver}"))
        })
    }
    fn databases(&self) -> Fut<Vec<String>> {
        self.schemas()
    }
    fn schemas(&self) -> Fut<Vec<String>> {
        let this = self.clone_handle();
        Box::pin(async move {
            let n = match this
                .command(
                    this.default_db,
                    vec!["CONFIG".into(), "GET".into(), "databases".into()],
                )
                .await
            {
                Ok(v) => match json_of(v) {
                    Value::Array(a) => a
                        .get(1)
                        .and_then(|x| x.as_str())
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(16),
                    Value::Object(o) => o
                        .get("databases")
                        .and_then(|x| x.as_str())
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(16),
                    _ => 16,
                },
                Err(_) => 16,
            };
            Ok((0..n).map(|i| format!("db{i}")).collect())
        })
    }
    fn objects(&self, schema: String) -> Fut<ObjectTree> {
        self.scan_keys(schema, "0".into(), String::new(), false)
    }
    fn scan_keys(
        &self,
        schema: String,
        cursor: String,
        pattern: String,
        all: bool,
    ) -> Fut<ObjectTree> {
        let this = self.clone_handle();
        Box::pin(async move {
            let index = db_index(&schema);
            let cursor = cursor.parse().unwrap_or(0);
            let (keys, next) = this.scan(index, cursor, &pattern, all).await?;
            let total = this.run(index, &["DBSIZE"]).await?.as_i64();
            Ok(ObjectTree {
                tables: keys.iter().map(|(k, _)| k.clone()).collect(),
                tags: keys.into_iter().collect(),
                cursor: (next != 0).then(|| next.to_string()),
                total,
                ..Default::default()
            })
        })
    }
    fn key_ttl(&self, schema: String, key: String) -> Fut<i64> {
        let this = self.clone_handle();
        Box::pin(async move {
            let v = this.run(db_index(&schema), &["TTL", &key]).await?;
            Ok(v.as_i64().unwrap_or(-2))
        })
    }
    fn set_key_ttl(&self, schema: String, key: String, ttl: Option<i64>) -> Fut<()> {
        let this = self.clone_handle();
        Box::pin(async move {
            let index = db_index(&schema);
            match ttl {
                Some(t) if t > 0 => this.run(index, &["EXPIRE", &key, &t.to_string()]).await?,
                Some(_) => return Err("A TTL is a number of seconds above 0.".into()),
                None => this.run(index, &["PERSIST", &key]).await?,
            };
            Ok(())
        })
    }
    fn columns(&self, schema: String, table: String) -> Fut<Vec<GridColumnMeta>> {
        let this = self.clone_handle();
        Box::pin(async move {
            let ty = this.key_type(db_index(&schema), &table).await?;
            Ok(columns(&ty))
        })
    }
    fn count(&self, schema: String, table: String, filter: Option<WhereClause>) -> Fut<i64> {
        let this = self.clone_handle();
        Box::pin(async move {
            let index = db_index(&schema);
            let terms = filter.map(|f| f.terms).unwrap_or_default();
            if !terms.is_empty() {
                let (_, rows) = this.rows(index, &table).await?;
                return Ok(rows.iter().filter(|r| keep(r, &terms)).count() as i64);
            }
            let len = match this.key_type(index, &table).await?.as_str() {
                "string" => return Ok(1),
                "hash" => "HLEN",
                "list" => "LLEN",
                "set" => "SCARD",
                "zset" => "ZCARD",
                "stream" => "XLEN",
                _ => return Ok(0),
            };
            let n = this.run(index, &[len, &table]).await?.as_i64().unwrap_or(0);
            Ok(n.min(ROW_CAP as i64))
        })
    }
    fn window(&self, req: WindowReq) -> Fut<Vec<Value>> {
        let this = self.clone_handle();
        Box::pin(async move {
            let (_, mut rows) = this.rows(db_index(&req.schema), &req.table).await?;
            if let Some(f) = &req.filter {
                rows.retain(|r| keep(r, &f.terms));
            }
            sort(&mut rows, req.order_by.as_deref());
            Ok(rows
                .into_iter()
                .skip(req.offset.max(0) as usize)
                .take(req.limit.max(0) as usize)
                .collect())
        })
    }
    fn query_rows(&self, sql: String, limit: i64) -> Fut<Vec<Value>> {
        let this = self.clone_handle();
        Box::pin(async move {
            let args = split_command(super::trim_sql(&sql).trim());
            if args.is_empty() {
                return Ok(Vec::new());
            }
            let v = json_of(this.command(this.default_db, args).await?);
            Ok(match v {
                Value::Array(items) => items
                    .into_iter()
                    .take(limit.max(0) as usize)
                    .enumerate()
                    .map(|(i, v)| serde_json::json!({ "#": i + 1, "value": v }))
                    .collect(),
                Value::Object(m) => m
                    .into_iter()
                    .map(|(k, v)| serde_json::json!({ "field": k, "value": v }))
                    .collect(),
                other => vec![serde_json::json!({ "result": other })],
            })
        })
    }
    fn query_columns(&self, _sql: String) -> Fut<Vec<String>> {
        Box::pin(async { Ok(vec!["result".to_string()]) })
    }
    fn exec(&self, sql: String) -> Fut<u64> {
        let this = self.clone_handle();
        Box::pin(async move {
            if let Some((index, args)) = this.ddl(&sql) {
                this.command(index, args).await?;
                return Ok(1);
            }
            Ok(this.query_rows(sql, i64::MAX).await?.len() as u64)
        })
    }
    fn batch(&self, stmts: Vec<Stmt>) -> Fut<u64> {
        let this = self.clone_handle();
        Box::pin(async move {
            let mut tombstones: Vec<(i64, String)> = Vec::new();
            for st in &stmts {
                let op = super::parse_grid_stmt(st)
                    .ok_or_else(|| format!("Redis can't run: {}", st.sql))?;
                let (GridOp::Insert { schema, table, .. }
                | GridOp::Update { schema, table, .. }
                | GridOp::Delete { schema, table, .. }) = &op;
                let index = schema.as_deref().map(db_index).unwrap_or(this.default_db);
                let key = table.clone();
                if this.edit(index, &key, op).await? && !tombstones.contains(&(index, key.clone()))
                {
                    tombstones.push((index, key));
                }
            }
            for (index, key) in tombstones {
                this.run(index, &["LREM", &key, "0", TOMBSTONE]).await?;
            }
            Ok(stmts.len() as u64)
        })
    }
    fn sessions(&self) -> Fut<Vec<Value>> {
        let this = self.clone_handle();
        Box::pin(async move {
            let v = json_of(
                this.command(this.default_db, vec!["CLIENT".into(), "LIST".into()])
                    .await?,
            );
            Ok(parse_client_list(v.as_str().unwrap_or_default()))
        })
    }
    fn signal_session(&self, id: String, kill: bool) -> Fut<()> {
        let this = self.clone_handle();
        Box::pin(async move {
            if !kill {
                return Err(crate::tr!("drivers.redis_close"));
            }
            let id = id
                .trim()
                .parse::<u64>()
                .map_err(|_| format!("'{id}' isn't a client id"))?;
            this.command(
                this.default_db,
                vec!["CLIENT".into(), "KILL".into(), "ID".into(), id.to_string()],
            )
            .await?;
            Ok(())
        })
    }
    fn script(&self, _kind: ObjKind, schema: String, name: String, which: Script) -> Fut<String> {
        let this = self.clone_handle();
        Box::pin(async move {
            let k = quote_arg(&name);
            Ok(match which {
                Script::Select => match this.key_type(db_index(&schema), &name).await?.as_str() {
                    "hash" => format!("HGETALL {k}"),
                    "list" => format!("LRANGE {k} 0 -1"),
                    "set" => format!("SMEMBERS {k}"),
                    "zset" => format!("ZRANGE {k} 0 -1 WITHSCORES"),
                    "stream" => format!("XRANGE {k} - +"),
                    _ => format!("GET {k}"),
                },
                Script::Drop | Script::Truncate => format!("DEL {k}"),
                _ => "# Redis keys have no schema: SET / HSET / LPUSH create them.".into(),
            })
        })
    }
}

impl Redis {
    fn clone_handle(&self) -> Arc<Redis> {
        Arc::new(Redis {
            info: self.info.clone(),
            default_db: self.default_db,
            conns: self.conns.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::drivers::live;
    use crate::engine::Engine;

    #[test]
    fn client_list_rows() {
        let rows = super::parse_client_list(
            "id=3 addr=127.0.0.1:5000 name= db=0 age=9 idle=0 cmd=client|list flags=N\n",
        );
        assert_eq!(rows[0]["id"], 3);
        assert_eq!(rows[0]["cmd"], "client|list");
    }

    #[test]
    fn commands_split() {
        assert_eq!(
            super::split_command(r#"SET "a b" 'c d' e\n"#),
            ["SET", "a b", "c d", "e\\n"]
        );
        assert_eq!(
            super::split_command(r#"SET k "x\"y""#),
            ["SET", "k", "x\"y"]
        );
    }

    #[test]
    fn grid_filter_sort_and_ddl() {
        use serde_json::json;
        let t = |column: &str, op, value: &str| crate::db::FilterTerm {
            column: column.into(),
            op,
            value: value.into(),
        };
        use crate::filter::FilterOp as F;
        let row = json!({ "member": "Alice", "score": 7.5 });
        assert!(super::keep(&row, &[t("member", F::Contains, "lic")]));
        assert!(super::keep(
            &row,
            &[t("score", F::Gt, "7"), t("member", F::HasPrefix, "Al")]
        ));
        assert!(!super::keep(&row, &[t("score", F::Between, "1, 7")]));
        let mut rows = vec![json!({ "index": 10 }), json!({ "index": 9 })];
        super::sort(&mut rows, Some(r#"ORDER BY "index" ASC"#));
        assert_eq!(rows[0]["index"], 9, "numbers sort as numbers");
        assert_eq!(super::quote_arg("user:1"), "user:1");
        assert_eq!(super::quote_arg(r#"a "b""#), r#""a \"b\"""#);
        assert_eq!(
            super::split_command(&format!("GET {}", super::quote_arg(r#"a "b\n""#)))[1],
            r#"a "b\n""#
        );
        let r = super::Redis {
            info: redis::ConnectionInfo {
                addr: redis::ConnectionAddr::Tcp("localhost".into(), 6379),
                redis: Default::default(),
            },
            default_db: 0,
            conns: Default::default(),
        };
        assert_eq!(
            r.ddl(r#"DROP TABLE "db3"."user:""1""#),
            Some((3, vec!["DEL".into(), "user:\"1".into()]))
        );
        assert_eq!(
            r.ddl(r#"ALTER TABLE "db0"."a" RENAME TO "b";"#),
            Some((0, vec!["RENAME".into(), "a".into(), "b".into()]))
        );
        assert_eq!(r.ddl("GET a"), None);
    }

    #[test]
    fn live_redis() {
        if !live::reachable(36379) {
            return;
        }
        let c = live::conn(Engine::Redis, 36379, "", "0");
        let rt = crate::db::runtime();
        let db = rt
            .block_on(crate::drivers::connect(
                &c,
                c.host.clone(),
                c.port,
                String::new(),
            ))
            .unwrap();
        let d = db.driver();
        for cmd in [
            "FLUSHDB",
            "SET user:1 alice@x",
            "HSET user:2 name bob plan pro",
            "RPUSH queue a b c d",
            "ZADD rank 2 bob 10 alice",
            "SADD tags x y",
            "EXPIRE user:1 3600",
            "EXPIRE user:2 3600",
        ] {
            rt.block_on(d.exec(cmd.into())).unwrap();
        }
        let tree = rt.block_on(d.objects("db0".into())).unwrap();
        assert_eq!(tree.tables, ["queue", "rank", "tags", "user:1", "user:2"]);
        assert_eq!(tree.tags["user:2"], "hash");
        let cols = |k: &str| -> Vec<String> {
            rt.block_on(d.columns("db0".into(), k.into()))
                .unwrap()
                .into_iter()
                .map(|m| m.name)
                .collect()
        };
        assert_eq!(cols("user:2"), ["field", "value"]);
        assert_eq!(cols("queue"), ["index", "value"]);
        assert_eq!(cols("rank"), ["member", "score"]);
        assert_eq!(cols("user:1"), ["value"]);
        let win = |k: &str, order: Option<&str>| {
            rt.block_on(d.window(crate::drivers::WindowReq {
                schema: "db0".into(),
                table: k.into(),
                filter: None,
                order_by: order.map(str::to_string),
                with_key: false,
                limit: 100,
                offset: 0,
            }))
            .unwrap()
        };
        let count = |k: &str| rt.block_on(d.count("db0".into(), k.into(), None)).unwrap();
        assert_eq!(
            win("user:2", Some(r#"ORDER BY "field" ASC"#))[1]["value"],
            "pro"
        );
        assert_eq!(
            win("rank", Some(r#"ORDER BY "score" DESC"#))[0]["member"],
            "alice"
        );
        assert_eq!(win("user:1", None)[0]["value"], "alice@x");
        assert_eq!((count("queue"), count("user:1")), (4, 1));
        // Grid saves on each type.
        let st = |sql: &str, p: &[&str]| crate::db::Stmt {
            sql: sql.into(),
            params: p.iter().map(|s| Some(s.to_string())).collect(),
        };
        rt.block_on(d.batch(vec![
            st(
                r#"UPDATE "db0"."user:1" SET "value" = ? WHERE "value" = ?"#,
                &["carol@x", "alice@x"],
            ),
            st(
                r#"UPDATE "db0"."user:2" SET "field" = ? WHERE "field" = ?"#,
                &["tier", "plan"],
            ),
            st(
                r#"INSERT INTO "db0"."user:2" ("field", "value") VALUES (?, ?)"#,
                &["age", "30"],
            ),
            st(r#"DELETE FROM "db0"."queue" WHERE "index" = ?"#, &["1"]),
            st(r#"DELETE FROM "db0"."queue" WHERE "index" = ?"#, &["2"]),
            st(
                r#"UPDATE "db0"."rank" SET "score" = ? WHERE "member" = ?"#,
                &["99", "bob"],
            ),
            st(
                r#"UPDATE "db0"."tags" SET "member" = ? WHERE "member" = ?"#,
                &["z", "x"],
            ),
        ]))
        .unwrap();
        let q = |cmd: &str| rt.block_on(d.query_rows(cmd.into(), 50)).unwrap();
        assert_eq!(q("GET user:1")[0]["result"], "carol@x");
        assert!(
            q("TTL user:1")[0]["result"].as_i64().unwrap() > 0,
            "TTL kept"
        );
        assert_eq!(q("HGET user:2 tier")[0]["result"], "pro");
        assert_eq!(q("HGET user:2 age")[0]["result"], "30");
        assert!(
            q("TTL user:2")[0]["result"].as_i64().unwrap() > 0,
            "hash TTL kept"
        );
        let queue: Vec<_> = q("LRANGE queue 0 -1")
            .iter()
            .map(|r| r["value"].clone())
            .collect();
        assert_eq!(queue, ["a", "d"]);
        assert_eq!(q("ZSCORE rank bob")[0]["result"], "99");
        assert_eq!(q("SISMEMBER tags z")[0]["result"], 1);
        // Sidebar Rename / Delete.
        rt.block_on(d.exec(r#"ALTER TABLE "db0"."tags" RENAME TO "labels""#.into()))
            .unwrap();
        rt.block_on(d.exec(r#"DROP TABLE "db0"."queue""#.into()))
            .unwrap();
        assert_eq!(
            rt.block_on(d.objects("db0".into())).unwrap().tables,
            ["labels", "rank", "user:1", "user:2"]
        );
        rt.block_on(d.exec("FLUSHDB".into())).unwrap();
    }

    #[test]
    fn live_redis_pages_ttl_new_keys() {
        if !live::reachable(36379) {
            return;
        }
        let c = live::conn(Engine::Redis, 36379, "", "4");
        let rt = crate::db::runtime();
        let db = rt
            .block_on(crate::drivers::connect(
                &c,
                c.host.clone(),
                c.port,
                String::new(),
            ))
            .unwrap();
        let d = db.driver();
        rt.block_on(d.exec("FLUSHDB".into())).unwrap();
        let mut mset = vec!["MSET".to_string()];
        for i in 0..3000 {
            mset.push(format!("k:{i}"));
            mset.push("v".into());
        }
        mset.extend(["user:1".into(), "a".into(), "user:2".into(), "b".into()]);
        rt.block_on(d.exec(mset.join(" "))).unwrap();
        // Pages: each stops past the page size with a cursor to go on from.
        let first = rt.block_on(d.objects("db4".into())).unwrap();
        assert_eq!(first.total, Some(3002));
        assert!(first.tables.len() < 3002, "{}", first.tables.len());
        let mut seen: std::collections::BTreeSet<String> = first.tables.into_iter().collect();
        let mut cursor = first.cursor;
        while let Some(cur) = cursor {
            let p = rt
                .block_on(d.scan_keys("db4".into(), cur, String::new(), false))
                .unwrap();
            seen.extend(p.tables);
            cursor = p.cursor;
        }
        assert_eq!(seen.len(), 3002);
        let all = rt
            .block_on(d.scan_keys("db4".into(), "0".into(), String::new(), true))
            .unwrap();
        assert_eq!((all.tables.len(), all.cursor), (3002, None));
        let found = rt
            .block_on(d.scan_keys("db4".into(), "0".into(), "*user*".into(), true))
            .unwrap();
        assert_eq!(found.tables, ["user:1", "user:2"]);
        // TTL.
        let ttl = |k: &str| rt.block_on(d.key_ttl("db4".into(), k.into())).unwrap();
        assert_eq!((ttl("user:1"), ttl("nope")), (-1, -2));
        rt.block_on(d.set_key_ttl("db4".into(), "user:1".into(), Some(600)))
            .unwrap();
        assert!((590..=600).contains(&ttl("user:1")));
        rt.block_on(d.set_key_ttl("db4".into(), "user:1".into(), None))
            .unwrap();
        assert_eq!(ttl("user:1"), -1);
        assert!(
            rt.block_on(d.set_key_ttl("db4".into(), "user:1".into(), Some(0)))
                .is_err()
        );
        // New keys: the first item's columns pick the type.
        let st = |key: &str, cols: &[(&str, &str)]| crate::db::Stmt {
            sql: format!(
                r#"INSERT INTO "db4"."{key}" ({}) VALUES ({})"#,
                cols.iter()
                    .map(|(c, _)| format!("\"{c}\""))
                    .collect::<Vec<_>>()
                    .join(", "),
                vec!["?"; cols.len()].join(", ")
            ),
            params: cols.iter().map(|(_, v)| Some(v.to_string())).collect(),
        };
        rt.block_on(d.batch(vec![
            st("n:hash", &[("field", "f"), ("value", "v")]),
            st("n:list", &[("index", "0"), ("value", "x")]),
            st("n:zset", &[("member", "m"), ("score", "2")]),
            st("n:stream", &[("fields", r#"{"field":"value"}"#)]),
            st("n:str", &[("value", "")]),
        ]))
        .unwrap();
        let ty = |k: &str| {
            rt.block_on(d.query_rows(format!("TYPE {k}"), 1)).unwrap()[0]["result"].clone()
        };
        assert_eq!(
            ["n:hash", "n:list", "n:zset", "n:stream", "n:str"].map(ty),
            ["hash", "list", "zset", "stream", "string"]
        );
        rt.block_on(d.exec("FLUSHDB".into())).unwrap();
    }
}
