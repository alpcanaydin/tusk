//! Export window: file name (+ placeholders), the fields to export, the
//! query that produces the rows, then CSV / JSON / SQL with their options.
//! Sources: tables of a schema (optionally the grid's filter) or a query
//! result already in memory. Several tables → one file each in a folder.

use crate::theme::TextCaption as _;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, Root, Sizable as _, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use crate::copy_as::{Target, plain};
use crate::db::{WhereClause, quote_ident};
use crate::tr;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Csv,
    Json,
    Sql,
}

impl Format {
    const ALL: [Format; 3] = [Format::Csv, Format::Json, Format::Sql];
    fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Json => "JSON",
            Format::Sql => "SQL",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Sql => "sql",
        }
    }
}

/// CSV quoting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quote {
    IfNeeded,
    Always,
    Never,
}

impl Quote {
    /// Display label; the enum itself is the stored value, the text is
    /// per-language.
    fn label(self) -> String {
        match self {
            Quote::IfNeeded => tr!("export.quote_if_needed"),
            Quote::Always => tr!("export.quote_all"),
            Quote::Never => tr!("export.quote_never"),
        }
    }
}

/// What is being exported.
#[derive(Clone)]
pub enum Source {
    /// Tables of a schema; `filter` = the grid's applied filter (one table).
    Tables {
        schema: String,
        all: Vec<String>,
        picked: Vec<String>,
        filter: Option<WhereClause>,
        /// Which of `all` are views: one SQL file creates them last, and
        /// inserts no rows into them.
        views: Vec<String>,
    },
    /// A query result already in memory.
    Result {
        title: String,
        columns: Vec<String>,
        rows: Vec<Vec<Value>>,
    },
}

#[derive(Clone)]
pub struct Options {
    pub format: Format,
    // CSV
    pub null_empty: bool,
    pub line_break_space: bool,
    pub header: bool,
    pub delimiter: char,
    pub quote: Quote,
    pub crlf: bool,
    pub decimal_comma: bool,
    // JSON
    pub pretty: bool,
    // SQL
    pub sql_drop: bool,
    pub sql_create: bool,
    pub sql_data: bool,
    /// Rows per INSERT statement (1 = one statement per row).
    pub sql_batch: usize,
    /// Several tables: one file that recreates them all.
    pub sql_one_file: bool,
    /// The exported connection's dialect (another one can be active by the
    /// time the export writes).
    pub dialect: crate::engine::Dialect,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            format: Format::Csv,
            null_empty: true,
            line_break_space: false,
            header: true,
            delimiter: ',',
            quote: Quote::IfNeeded,
            crlf: false,
            decimal_comma: false,
            pretty: true,
            sql_drop: false,
            sql_create: true,
            sql_data: true,
            sql_batch: 1,
            sql_one_file: true,
            dialect: crate::db::dialect(),
        }
    }
}

fn csv_cell(v: &Value, o: &Options) -> String {
    let mut s = match v {
        Value::Null if o.null_empty => String::new(),
        Value::Null => "NULL".into(),
        Value::Number(n) if o.decimal_comma => n.to_string().replace('.', ","),
        other => plain(other),
    };
    if o.line_break_space {
        s = s.replace("\r\n", " ").replace(['\n', '\r'], " ");
    }
    let needs = s.contains([o.delimiter, '"', '\n', '\r']);
    match o.quote {
        Quote::Always => format!("\"{}\"", s.replace('"', "\"\"")),
        Quote::IfNeeded if needs => format!("\"{}\"", s.replace('"', "\"\"")),
        _ => s,
    }
}

/// File contents for one table / result, `columns` already narrowed to the
/// picked fields.
pub fn render(
    opts: &Options,
    target: Option<(&str, &str)>,
    create_sql: Option<&str>,
    columns: &[String],
    rows: &[Vec<Value>],
) -> String {
    match opts.format {
        Format::Csv => {
            let nl = if opts.crlf { "\r\n" } else { "\n" };
            let d = opts.delimiter.to_string();
            let mut out: Vec<String> = Vec::new();
            if opts.header {
                out.push(
                    columns
                        .iter()
                        .map(|c| csv_cell(&Value::String(c.clone()), opts))
                        .collect::<Vec<_>>()
                        .join(&d),
                );
            }
            for row in rows {
                out.push(
                    (0..columns.len())
                        .map(|i| csv_cell(row.get(i).unwrap_or(&Value::Null), opts))
                        .collect::<Vec<_>>()
                        .join(&d),
                );
            }
            out.join(nl) + nl
        }
        Format::Json => {
            let objs: Vec<Value> = rows
                .iter()
                .map(|row| {
                    Value::Object(
                        columns
                            .iter()
                            .enumerate()
                            .map(|(i, c)| {
                                // JSON keeps NULL as null ("Convert NULL to
                                // EMPTY" is a CSV option).
                                let v = row.get(i).cloned().unwrap_or(Value::Null);
                                (c.clone(), v)
                            })
                            .collect(),
                    )
                })
                .collect();
            let v = Value::Array(objs);
            if opts.pretty {
                serde_json::to_string_pretty(&v).unwrap_or_default()
            } else {
                v.to_string()
            }
        }
        Format::Sql => {
            let d = opts.dialect;
            // A MySQL schema is the database, and CREATE TABLE doesn't name
            // it: neither may the rest, or an import into another database
            // would write to the one that was exported.
            let target =
                target.map(|(schema, table)| (if names_database(d) { "" } else { schema }, table));
            let mut parts: Vec<String> = Vec::new();
            if let Some((schema, table)) = target {
                let q = table_name(d, schema, table);
                if opts.sql_drop {
                    parts.push(format!("DROP TABLE IF EXISTS {q};"));
                }
                if opts.sql_create
                    && let Some(c) = create_sql
                {
                    parts.push(c.to_string());
                }
            }
            if opts.sql_data && !rows.is_empty() {
                let t = target.map(|(schema, table)| Target {
                    schema,
                    table,
                    key: &[],
                });
                parts.push(multi_insert(d, columns, rows, t.as_ref(), opts.sql_batch));
            }
            parts.join("\n\n") + "\n"
        }
    }
}

/// Whether this engine's "schema" is the database itself.
fn names_database(d: crate::engine::Dialect) -> bool {
    d == crate::engine::Dialect::MySql
}

/// `schema.table`, or the bare table when there is no schema to name.
fn table_name(d: crate::engine::Dialect, schema: &str, table: &str) -> String {
    if schema.is_empty() {
        d.quote(table)
    } else {
        format!("{}.{}", d.quote(schema), d.quote(table))
    }
}

/// `INSERT … VALUES (…), (…), …` with `batch` rows per statement.
fn multi_insert(
    d: crate::engine::Dialect,
    columns: &[String],
    rows: &[Vec<Value>],
    t: Option<&Target>,
    batch: usize,
) -> String {
    let table = t
        .map(|t| table_name(d, t.schema, t.table))
        .unwrap_or_else(|| "\"table\"".into());
    let cols = columns
        .iter()
        .map(|c| d.quote(c))
        .collect::<Vec<_>>()
        .join(", ");
    let batch = batch.max(1);
    let first = if batch == 1 { " " } else { "\n    " };
    rows.chunks(batch)
        .map(|chunk| {
            let vals = chunk
                .iter()
                .map(|row| {
                    let v = (0..columns.len())
                        .map(|i| {
                            crate::copy_as::sql_literal_in(d, row.get(i).unwrap_or(&Value::Null))
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("({v})")
                })
                .collect::<Vec<_>>()
                .join(",\n    ");
            format!("INSERT INTO {table} ({cols}) VALUES{first}{vals};")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Keep only the picked fields (in source order); empty = all.
fn narrow(
    columns: &[String],
    rows: Vec<Vec<Value>>,
    fields: &[String],
) -> (Vec<String>, Vec<Vec<Value>>) {
    if fields.is_empty() {
        return (columns.to_vec(), rows);
    }
    let keep: Vec<usize> = (0..columns.len())
        .filter(|i| fields.contains(&columns[*i]))
        .collect();
    let cols = keep.iter().map(|&i| columns[i].clone()).collect();
    let rows = rows
        .into_iter()
        .map(|r| {
            keep.iter()
                .map(|&i| r.get(i).cloned().unwrap_or(Value::Null))
                .collect()
        })
        .collect();
    (cols, rows)
}

#[derive(Default)]
struct OpenExport(Option<AnyWindowHandle>);
impl Global for OpenExport {}

pub struct ExportWindow {
    focus: FocusHandle,
    pool: Option<crate::db::Db>,
    source: Source,
    opts: Options,
    file_name: Entity<InputState>,
    /// Columns of the single table / result (for the fields picker).
    columns: Vec<String>,
    /// Picked fields; empty = all.
    fields: Vec<String>,
    /// Opened for several tables (Export Tables…): the table list stays,
    /// whatever is ticked; the fields picker joins it for a single table.
    multi: bool,
    busy: bool,
    notice: Option<(bool, String)>,
    /// The last export's file, for "Show in Finder". Revealing it right away
    /// pulled Finder to the front mid-flow and left Ramen's windows stale.
    saved: Option<PathBuf>,
}

impl ExportWindow {
    pub fn open(pool: Option<crate::db::Db>, source: Source, cx: &mut App) {
        if let Some(handle) = cx.default_global::<OpenExport>().0 {
            let _ = cx.update_window(handle, |_, window, _| window.remove_window());
        }
        let bounds = Bounds::centered(None, size(px(560.), px(660.)), cx);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(500.), px(480.))),
                focus: !crate::background(),
                kind: crate::theme::secondary_window_kind(),
                ..TitleBar::window_options()
            },
            move |window, cx| {
                let view = cx.new(|cx| ExportWindow::new(pool, source, window, cx));
                view.read(cx).focus.clone().focus(window, cx);
                cx.new(|cx| Root::new(view, window, cx))
            },
        );
        match result {
            Ok(h) => cx.set_global(OpenExport(Some(h.into()))),
            Err(e) => log::warn!("export window failed to open: {e}"),
        }
    }

    fn new(
        pool: Option<crate::db::Db>,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = match &source {
            Source::Tables { picked, .. } if picked.len() == 1 => picked[0].clone(),
            Source::Tables { .. } => "{table}".into(),
            Source::Result { title, .. } => title.clone(),
        };
        let file_name = cx.new(|cx| {
            let mut st = InputState::new(window, cx);
            st.set_value(base, window, cx);
            st
        });
        let columns = match &source {
            Source::Result { columns, .. } => columns.clone(),
            _ => Vec::new(),
        };
        let multi = matches!(&source, Source::Tables { picked, .. } if picked.len() != 1);
        let mut this = Self {
            focus: cx.focus_handle(),
            pool,
            multi,
            source,
            opts: Options::default(),
            file_name,
            columns,
            fields: Vec::new(),
            busy: false,
            notice: None,
            saved: None,
        };
        this.load_columns(cx);
        this
    }

    /// One table: fetch its columns for the fields picker.
    fn load_columns(&mut self, cx: &mut Context<Self>) {
        let (Some(pool), Source::Tables { schema, picked, .. }) = (self.pool.clone(), &self.source)
        else {
            return;
        };
        if picked.len() != 1 {
            self.columns.clear();
            return;
        }
        let (schema, table) = (schema.clone(), picked[0].clone());
        cx.spawn(async move |weak, cx: &mut AsyncApp| {
            let cols = crate::db::fetch_columns(&pool, &schema, &table).await;
            let _ = weak.update(cx, |this: &mut ExportWindow, cx| {
                if let Ok(c) = cols {
                    this.columns = c.into_iter().map(|m| m.name).collect();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn picked_count(&self) -> usize {
        match &self.source {
            Source::Tables { picked, .. } => picked.len(),
            Source::Result { .. } => 1,
        }
    }

    /// The SELECT that produces the exported rows (shown, read-only).
    fn export_query(&self) -> String {
        let cols = if self.fields.is_empty() {
            "*".to_string()
        } else {
            self.fields
                .iter()
                .map(|f| quote_ident(f))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match &self.source {
            Source::Tables {
                schema,
                picked,
                filter,
                ..
            } => picked
                .iter()
                .map(|t| {
                    let mut q = format!(
                        "SELECT {cols} FROM {}.{}",
                        quote_ident(schema),
                        quote_ident(t)
                    );
                    if let Some(w) = filter {
                        q.push_str(&format!(" WHERE {}", crate::filter::display_sql(w)));
                    }
                    q + ";"
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Source::Result { title, .. } => {
                format!("-- {}", tr!("export.result_note", title = title.clone()))
            }
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.picked_count() == 0 || self.busy {
            return;
        }
        let template = self.file_name.read(cx).value().to_string();
        let now = chrono::Local::now();
        let fill = move |table: &str| {
            let n = template
                .replace("{table}", table)
                .replace("{date}", &now.format("%Y-%m-%d").to_string())
                .replace("{time}", &now.format("%H-%M-%S").to_string());
            if n.trim().is_empty() {
                table.to_string()
            } else {
                n.replace('/', "-")
            }
        };
        let several = self.picked_count() > 1;
        let one_file = several && self.opts.format == Format::Sql && self.opts.sql_one_file;
        let many = several && !one_file;
        let ext = self.opts.format.ext();
        let first = match &self.source {
            Source::Tables { schema, .. } if one_file => schema.clone(),
            Source::Tables { picked, .. } => picked.first().cloned().unwrap_or_default(),
            Source::Result { title, .. } => title.clone(),
        };
        let home = dirs::home_dir().unwrap_or_default().join("Downloads");
        let dest = if many {
            Dest::Dir(cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(tr!("export.here").into()),
            }))
        } else {
            let name = format!("{}.{ext}", fill(&first));
            Dest::File(cx.prompt_for_new_path(&home, Some(&name)))
        };
        let (pool, source, opts, fields) = (
            self.pool.clone(),
            self.source.clone(),
            self.opts.clone(),
            self.fields.clone(),
        );
        cx.spawn(async move |weak, cx: &mut AsyncApp| {
            let target: Option<PathBuf> = match dest {
                Dest::Dir(rx) => rx
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .flatten()
                    .and_then(|v| v.into_iter().next()),
                Dest::File(rx) => rx.await.ok().and_then(|r| r.ok()).flatten(),
            };
            let Some(target) = target else { return };
            let _ = weak.update(cx, |this: &mut ExportWindow, cx| {
                this.busy = true;
                this.saved = None;
                this.notice = Some((true, tr!("export.running")));
                cx.notify();
            });
            let result = if one_file {
                run_one_file(pool, source, opts, target.clone()).await
            } else {
                run_export(pool, source, opts, fields, target.clone(), many, fill).await
            };
            let _ = weak.update(cx, |this: &mut ExportWindow, cx| {
                this.busy = false;
                this.notice = Some(match result {
                    Ok(n) => {
                        this.saved = Some(target.clone());
                        (
                            true,
                            tr!(
                                "export.done",
                                rows = crate::sql::n_rows(n),
                                path = target.display().to_string()
                            ),
                        )
                    }
                    Err(e) => (false, e),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

enum Dest {
    Dir(futures::channel::oneshot::Receiver<anyhow::Result<Option<Vec<PathBuf>>>>),
    File(futures::channel::oneshot::Receiver<anyhow::Result<Option<PathBuf>>>),
}

/// `tables` with every table after the ones its foreign keys point at
/// (`refs`: table → referenced tables). Tables in a cycle keep their order.
fn by_references(
    tables: &[String],
    refs: &std::collections::HashMap<String, Vec<String>>,
) -> Vec<String> {
    let mut left = tables.to_vec();
    let mut out: Vec<String> = Vec::new();
    while !left.is_empty() {
        let next = left
            .iter()
            .position(|t| {
                refs.get(t)
                    .into_iter()
                    .flatten()
                    .all(|r| r == t || !left.contains(r))
            })
            .unwrap_or(0);
        out.push(left.remove(next));
    }
    out
}

/// The table of a column's `other_table(col)` reference.
fn referenced_table(fk: &str) -> String {
    let t = fk.split('(').next().unwrap_or(fk).trim();
    let t = t.rsplit('.').next().unwrap_or(t);
    t.trim_matches(['"', '`', '[', ']']).to_string()
}

/// Every picked table in one SQL script that runs top to bottom: drops
/// (dependents first), then each table with its rows after the tables it
/// references, then the views.
async fn run_one_file(
    pool: Option<crate::db::Db>,
    source: Source,
    opts: Options,
    target: PathBuf,
) -> Result<usize, String> {
    use crate::objects::{ObjKind, Script, script};
    use std::io::Write as _;
    let Source::Tables {
        schema,
        picked,
        views,
        ..
    } = source
    else {
        return Ok(0);
    };
    let pool = pool.ok_or_else(|| tr!("export.not_connected"))?;
    let d = pool.dialect();
    let (views, tables): (Vec<String>, Vec<String>) =
        picked.into_iter().partition(|t| views.contains(t));
    let mut refs = std::collections::HashMap::new();
    for t in &tables {
        let cols = crate::db::fetch_columns(&pool, &schema, t).await?;
        let to: Vec<String> = cols
            .iter()
            .filter_map(|c| c.foreign_key.as_deref().map(referenced_table))
            .collect();
        refs.insert(t.clone(), to);
    }
    let tables = by_references(&tables, &refs);

    // Written table by table, to a file next to the target that replaces it
    // at the end: a failed export leaves no half dump behind.
    let part = target.with_extension("sql.part");
    let io = |e: std::io::Error| format!("{}: {e}", part.display());
    let mut total = 0;
    let result = async {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&part).map_err(io)?);
        if opts.sql_drop {
            let drops = views
                .iter()
                .map(|v| (ObjKind::View, v))
                .chain(tables.iter().rev().map(|t| (ObjKind::Table, t)));
            for (kind, name) in drops {
                let what = if kind == ObjKind::View {
                    "VIEW"
                } else {
                    "TABLE"
                };
                let q = table_name(d, if names_database(d) { "" } else { &schema }, name);
                writeln!(out, "DROP {what} IF EXISTS {q};").map_err(io)?;
            }
            writeln!(out).map_err(io)?;
        }
        let each = Options {
            sql_drop: false,
            dialect: d,
            ..opts.clone()
        };
        for table in &tables {
            let create = if opts.sql_create {
                Some(script(&pool, ObjKind::Table, &schema, table, Script::Create).await?)
            } else {
                None
            };
            let (columns, rows) = if opts.sql_data {
                crate::objects::fetch_all_rows(&pool, &schema, table, None).await?
            } else {
                Default::default()
            };
            total += rows.len();
            let text = render(
                &each,
                Some((&schema, table)),
                create.as_deref(),
                &columns,
                &rows,
            );
            writeln!(out, "{text}").map_err(io)?;
        }
        if opts.sql_create {
            for v in &views {
                let mut text = script(&pool, ObjKind::View, &schema, v, Script::Create).await?;
                if names_database(d) {
                    text = text.replace(&format!("{}.", d.quote(&schema)), "");
                }
                let text = text.trim_end();
                let end = if text.ends_with(';') { "" } else { ";" };
                writeln!(out, "{text}{end}\n").map_err(io)?;
            }
        }
        out.flush().map_err(io)
    }
    .await;
    let result = result.and_then(|()| std::fs::rename(&part, &target).map_err(io));
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result.map(|()| total)
}

/// Fetch + render + write; returns the number of exported rows.
async fn run_export(
    pool: Option<crate::db::Db>,
    source: Source,
    opts: Options,
    fields: Vec<String>,
    target: PathBuf,
    many: bool,
    fill: impl Fn(&str) -> String,
) -> Result<usize, String> {
    let write = |path: PathBuf, text: String| {
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    match source {
        Source::Result { columns, rows, .. } => {
            let (cols, rows) = narrow(&columns, rows, &fields);
            write(target, render(&opts, None, None, &cols, &rows))?;
            Ok(rows.len())
        }
        Source::Tables {
            schema,
            picked,
            filter,
            ..
        } => {
            let pool = pool.ok_or_else(|| tr!("export.not_connected"))?;
            let opts = Options {
                dialect: pool.dialect(),
                ..opts
            };
            let mut total = 0;
            for table in &picked {
                let (columns, rows) =
                    crate::objects::fetch_all_rows(&pool, &schema, table, filter.clone()).await?;
                let (columns, rows) = narrow(&columns, rows, &fields);
                let create = if opts.format == Format::Sql && opts.sql_create {
                    Some(
                        crate::objects::script(
                            &pool,
                            crate::objects::ObjKind::Table,
                            &schema,
                            table,
                            crate::objects::Script::Create,
                        )
                        .await
                        .unwrap_or_default(),
                    )
                } else {
                    None
                };
                let text = render(
                    &opts,
                    Some((&schema, table)),
                    create.as_deref(),
                    &columns,
                    &rows,
                );
                let path = if many {
                    target.join(format!("{}.{}", fill(table), opts.format.ext()))
                } else {
                    target.clone()
                };
                write(path, text)?;
                total += rows.len();
            }
            Ok(total)
        }
    }
}

/// `label  [control]` row of the options card (label right-aligned).
fn opt_row(label: String, control: impl IntoElement, fg: Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .w(px(96.))
                .flex_none()
                .text_right()
                .text_sm()
                .text_color(fg)
                .child(label),
        )
        .child(div().w(px(180.)).child(control))
}

type SetOpt = fn(&mut Options);

impl ExportWindow {
    fn render_inner(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (bg, fg, muted, border, card, accent) = (
            t.background,
            t.foreground,
            t.muted_foreground,
            t.border,
            t.group_box,
            t.accent,
        );
        let (ok_c, err_c) = (t.green, t.red);
        let label = |s: String| div().text_sm().text_color(fg).pb_1().child(s);
        let view = cx.entity();

        let title = match &self.source {
            Source::Tables { picked, filter, .. } if picked.len() == 1 && filter.is_some() => {
                tr!("export.title_filter")
            }
            Source::Tables { picked, .. } if picked.len() == 1 => {
                tr!("export.title_table", name = picked[0].clone())
            }
            Source::Tables { picked, .. } => {
                tr!("export.title_tables", count = picked.len())
            }
            Source::Result { .. } => tr!("export.title_result"),
        };

        // File name + Customize (placeholders).
        let v = view.clone();
        let file_row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .text_color(fg)
                    .child(tr!("common.file_name")),
            )
            .child(div().flex_1().child(Input::new(&self.file_name).small()))
            .child(
                Button::new("exp-customize")
                    .label(tr!("common.customize"))
                    .small()
                    .dropdown_menu(move |mut menu, _, _| {
                        for (l, tok) in [
                            (tr!("export.token_table"), "{table}"),
                            (tr!("common.token_date"), "{date}"),
                            (tr!("common.token_time"), "{time}"),
                        ] {
                            let v = v.clone();
                            menu =
                                menu.item(PopupMenuItem::new(l).on_click(move |_, window, cx| {
                                    v.update(cx, |this, cx| {
                                        this.file_name.update(cx, |st, cx| {
                                            let cur = st.value().to_string();
                                            let sep = if cur.is_empty() || cur.ends_with('_') {
                                                ""
                                            } else {
                                                "_"
                                            };
                                            st.set_value(format!("{cur}{sep}{tok}"), window, cx);
                                        });
                                    });
                                }));
                        }
                        menu
                    }),
            );

        // Export Tables… → table list (kept while ticking); exactly one
        // table / a result → field chips (under the list when both).
        let single = match &self.source {
            Source::Tables { picked, .. } => picked.len() == 1,
            Source::Result { .. } => true,
        };
        let tables_picker: Option<AnyElement> =
            if let (true, Source::Tables { all, picked, .. }) = (self.multi, &self.source) {
                let mut list = div().flex().flex_col().gap_1();
                for (i, name) in all.iter().enumerate() {
                    let (checked, n2) = (picked.contains(name), name.clone());
                    list = list.child(
                        Checkbox::new(SharedString::from(format!("exp-t-{i}")))
                            .label(name.clone())
                            .checked(checked)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                if let Source::Tables { picked, .. } = &mut this.source {
                                    picked.retain(|p| *p != n2);
                                    if *on {
                                        picked.push(n2.clone());
                                    }
                                }
                                this.fields.clear();
                                this.load_columns(cx);
                                cx.notify();
                            })),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .child(label(tr!("export.tables_label")))
                    .child(
                        div()
                            .id("exp-tables")
                            .max_h(px(150.))
                            .overflow_y_scroll()
                            .p_2()
                            .rounded(crate::theme::RADIUS_MD)
                            .border_1()
                            .border_color(border)
                            .bg(card)
                            .child(list),
                    )
                    .into_any_element()
                    .into()
            } else {
                None
            };
        let fields_picker: Option<AnyElement> = if single {
            // Field chips: highlighted = exported; click to toggle.
            let mut chips = div().flex().flex_wrap().gap_1();
            for (i, c) in self.columns.iter().enumerate() {
                let on = self.fields.is_empty() || self.fields.contains(c);
                let name = c.clone();
                chips = chips.child(
                    div()
                        .id(("exp-field", i))
                        .px_1p5()
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .rounded(crate::theme::RADIUS_SM)
                        .text_caption()
                        .font_family(crate::settings::table_font())
                        .when(on, |d| d.bg(accent.opacity(0.22)).text_color(fg))
                        .when(!on, |d| d.border_1().border_color(border).text_color(muted))
                        .child(c.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.fields.is_empty() {
                                this.fields = this.columns.clone();
                            }
                            match this.fields.iter().position(|f| *f == name) {
                                Some(p) => {
                                    this.fields.remove(p);
                                }
                                None => this.fields.push(name.clone()),
                            }
                            if this.fields.len() == this.columns.len() {
                                this.fields.clear();
                            }
                            cx.notify();
                        })),
                );
            }
            let hint = if self.fields.is_empty() {
                tr!("export.all_fields")
            } else {
                tr!(
                    "export.fields_of",
                    picked = self.fields.len(),
                    total = self.columns.len()
                )
            };
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(label(tr!("export.fields_label")))
                        .child(div().text_caption().text_color(muted).child(hint)),
                )
                .child(
                    div()
                        .id("exp-fields")
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded(crate::theme::RADIUS_MD)
                        .border_1()
                        .border_color(border)
                        .bg(card)
                        .child(chips),
                )
                .into_any_element()
                .into()
        } else {
            None
        };

        let query = div()
            .flex()
            .flex_col()
            .child(label(tr!("export.query_label")))
            .child(
                div()
                    .id("exp-query")
                    .max_h(px(64.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(crate::theme::RADIUS_MD)
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .text_caption()
                    .font_family(crate::settings::table_font())
                    .text_color(muted)
                    .child(self.export_query()),
            );

        // Format tabs.
        let mut tabs = div()
            .flex()
            .gap_0p5()
            .p_0p5()
            .rounded(crate::theme::RADIUS_MD)
            .bg(fg.opacity(0.06));
        for f in Format::ALL {
            let active = self.opts.format == f;
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("fmt-{}", f.label())))
                    .px_3()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .rounded(crate::theme::RADIUS_SM)
                    .text_caption()
                    .text_color(if active { fg } else { muted })
                    .when(active, |d| d.bg(fg.opacity(0.12)))
                    .when(!active, |d| d.hover(|d| d.text_color(fg)))
                    .child(f.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.opts.format = f;
                        cx.notify();
                    })),
            );
        }

        let o = self.opts.clone();
        let check = |id: &'static str, text: String, on: bool, f: fn(&mut Options, bool)| {
            Checkbox::new(id)
                .label(text)
                .checked(on)
                .on_click(
                    cx.listener(move |this: &mut ExportWindow, v: &bool, _, cx| {
                        f(&mut this.opts, *v);
                        cx.notify();
                    }),
                )
        };
        // (display label, setter): the setters pick the stored values, the
        // labels are per-language; delimiter chars / escapes stay canonical.
        let pick = |id: &'static str, current: String, options: Vec<(String, SetOpt)>| {
            let v = cx.entity();
            Button::new(id)
                .label(current)
                .small()
                .w_full()
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    for (text, set) in options.clone() {
                        let v = v.clone();
                        menu = menu.item(PopupMenuItem::new(text).on_click(move |_, _, cx| {
                            v.update(cx, |this, cx| {
                                set(&mut this.opts);
                                cx.notify();
                            });
                        }));
                    }
                    menu
                })
        };
        let options: AnyElement = match o.format {
            Format::Csv => {
                let delim = match o.delimiter {
                    '\t' => tr!("export.tab"),
                    c => c.to_string(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(check(
                        "exp-null",
                        tr!("export.null_empty"),
                        o.null_empty,
                        |o, v| o.null_empty = v,
                    ))
                    .child(check(
                        "exp-lb",
                        tr!("export.lb_space"),
                        o.line_break_space,
                        |o, v| o.line_break_space = v,
                    ))
                    .child(check(
                        "exp-header",
                        tr!("export.header_row"),
                        o.header,
                        |o, v| o.header = v,
                    ))
                    .child(div().h(px(4.)))
                    .child(opt_row(
                        tr!("export.delimiter"),
                        pick(
                            "exp-delim",
                            delim,
                            vec![
                                (",".into(), |o| o.delimiter = ','),
                                (";".into(), |o| o.delimiter = ';'),
                                (tr!("export.tab"), |o| o.delimiter = '\t'),
                                ("|".into(), |o| o.delimiter = '|'),
                            ],
                        ),
                        fg,
                    ))
                    .child(opt_row(
                        tr!("export.quoting"),
                        pick(
                            "exp-quote",
                            o.quote.label(),
                            vec![
                                (tr!("export.quote_if_needed"), |o| o.quote = Quote::IfNeeded),
                                (tr!("export.quote_all"), |o| o.quote = Quote::Always),
                                (tr!("export.quote_never"), |o| o.quote = Quote::Never),
                            ],
                        ),
                        fg,
                    ))
                    .child(opt_row(
                        tr!("export.line_break"),
                        pick(
                            "exp-nl",
                            if o.crlf { "\\r\\n" } else { "\\n" }.into(),
                            vec![
                                ("\\n".into(), |o| o.crlf = false),
                                ("\\r\\n".into(), |o| o.crlf = true),
                            ],
                        ),
                        fg,
                    ))
                    .child(opt_row(
                        tr!("export.decimal"),
                        pick(
                            "exp-dec",
                            if o.decimal_comma { "," } else { "." }.into(),
                            vec![
                                (".".into(), |o| o.decimal_comma = false),
                                (",".into(), |o| o.decimal_comma = true),
                            ],
                        ),
                        fg,
                    ))
                    .into_any_element()
            }
            Format::Json => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(check(
                    "exp-pretty",
                    tr!("export.pretty"),
                    o.pretty,
                    |o, v| o.pretty = v,
                ))
                .into_any_element(),
            Format::Sql => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(check(
                    "exp-drop",
                    tr!("export.include_drop"),
                    o.sql_drop,
                    |o, v| o.sql_drop = v,
                ))
                .child(check(
                    "exp-create",
                    tr!("export.include_create"),
                    o.sql_create,
                    |o, v| o.sql_create = v,
                ))
                .child(check(
                    "exp-data",
                    tr!("export.include_data"),
                    o.sql_data,
                    |o, v| o.sql_data = v,
                ))
                .when(self.multi, |d| {
                    d.child(check(
                        "exp-one-file",
                        tr!("export.one_file"),
                        o.sql_one_file,
                        |o, v| o.sql_one_file = v,
                    ))
                })
                .child(div().h(px(4.)))
                .child(opt_row(
                    tr!("export.rows_per_insert"),
                    pick(
                        "exp-batch",
                        o.sql_batch.to_string(),
                        vec![
                            ("1".into(), |o| o.sql_batch = 1),
                            ("100".into(), |o| o.sql_batch = 100),
                            ("500".into(), |o| o.sql_batch = 500),
                            ("1000".into(), |o| o.sql_batch = 1000),
                        ],
                    ),
                    fg,
                ))
                .into_any_element(),
        };
        let format_card = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .p_3()
            .rounded(crate::theme::RADIUS_LG)
            .border_1()
            .border_color(border)
            .bg(card)
            .child(tabs)
            .child(options);

        let n = self.picked_count();
        div()
            .track_focus(&self.focus)
            .key_context(crate::dialog_keys::CONTEXT)
            .on_action(crate::dialog_keys::close)
            .on_action(
                cx.listener(|this, _: &crate::dialog_keys::DialogConfirm, _, cx| this.start(cx)),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            .font_family(crate::settings::ui_font())
            .child(
                TitleBar::new()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .justify_center()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(div().w(px(60.))),
            )
            .child(
                div()
                    .id("exp-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .px_5()
                    .pt_3()
                    .pb_4()
                    .child(file_row)
                    .children(tables_picker)
                    .children(fields_picker)
                    .child(query)
                    .child(format_card),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(border)
                    .child(div().flex_1().min_w_0().children(self.notice.clone().map(
                        |(ok, msg)| {
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_caption()
                                .text_color(if ok { ok_c } else { err_c })
                                .child(
                                    Icon::new(if ok {
                                        IconName::Check
                                    } else {
                                        IconName::CircleAlert
                                    })
                                    .size(px(12.)),
                                )
                                .child(msg)
                        },
                    )))
                    .children(self.saved.clone().map(|path| {
                        Button::new("exp-reveal")
                            .label(crate::theme::reveal_label())
                            .small()
                            .on_click(move |_, _, cx| cx.reveal_path(&path))
                    }))
                    .child(
                        Button::new("exp-cancel")
                            .label(tr!("common.cancel"))
                            .small()
                            .on_click(|_, window, _| window.remove_window()),
                    )
                    .child(
                        Button::new("exp-go")
                            .label(if n > 1 {
                                tr!("export.tables_dots", count = n)
                            } else {
                                tr!("objects.export_dots")
                            })
                            .small()
                            .primary()
                            .disabled(n == 0 || self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                    ),
            )
    }
}

impl Render for ExportWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Finished results go out as toasts; progress stays inline.
        if !self.busy
            && let Some((ok, msg)) = self.notice.take()
        {
            crate::toast::push_top(window, cx, Some(ok), msg);
        }
        div()
            .size_full()
            .relative()
            .child(self.render_inner(window, cx))
            .children(gpui_kit::component::Root::render_notification_layer(
                window, cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Format, Options, Quote, render};
    use serde_json::json;

    #[test]
    fn csv_options_and_sql_batches() {
        let cols = vec!["id".to_string(), "note".to_string(), "price".to_string()];
        let rows = vec![
            vec![json!(1), json!("a;b\nc"), json!(2.5)],
            vec![json!(2), json!(null), json!(3)],
        ];
        let mut o = Options {
            delimiter: ';',
            line_break_space: true,
            decimal_comma: true,
            ..Options::default()
        };
        assert_eq!(
            render(&o, None, None, &cols, &rows),
            "id;note;price\n1;\"a;b c\";2,5\n2;;3\n"
        );
        o.quote = Quote::Always;
        o.header = false;
        o.null_empty = false;
        assert!(render(&o, None, None, &cols, &rows).starts_with("\"1\";\"a;b c\""));
        o.format = Format::Sql;
        o.sql_create = false;
        o.sql_batch = 100;
        let sql = render(&o, Some(("public", "t")), None, &cols, &rows);
        assert!(sql.starts_with(
            "INSERT INTO \"public\".\"t\" (\"id\", \"note\", \"price\") VALUES\n    (1, "
        ));
        assert_eq!(sql.matches("INSERT").count(), 1);
    }

    /// A row parsed from Postgres JSON keeps every digit in CSV, JSON and SQL.
    #[test]
    fn exact_numbers_survive_every_format() {
        let row: serde_json::Value = serde_json::from_str(
            r#"{"a": 12345678901234567890.123456789, "b": 100000000000000000000000001,
                "c": 1.10, "d": 9223372036854775807, "e": 0.1, "f": {"p": 1.50}}"#,
        )
        .unwrap();
        let cols: Vec<String> = ["a", "b", "c", "d", "e", "f"].map(String::from).to_vec();
        let rows = vec![cols.iter().map(|c| row[c].clone()).collect::<Vec<_>>()];
        let digits = [
            "12345678901234567890.123456789",
            "100000000000000000000000001",
            "1.10",
            "9223372036854775807",
            "0.1",
            "1.50",
        ];
        for format in [Format::Csv, Format::Json, Format::Sql] {
            let o = Options {
                format,
                ..Options::default()
            };
            let out = render(&o, Some(("public", "t")), None, &cols, &rows);
            for d in digits {
                assert!(out.contains(d), "{} lost {d}: {out}", o.format.label());
            }
        }
    }

    /// NULL stays null in JSON even with the CSV "Convert NULL to EMPTY" on.
    #[test]
    fn referenced_tables_come_first() {
        let t = |s: &str| s.to_string();
        assert_eq!(super::referenced_table("shop.\"users\"(id)"), "users");
        let tables = [t("items"), t("orders"), t("users"), t("a"), t("b")];
        let refs = std::collections::HashMap::from([
            (t("items"), vec![t("orders"), t("elsewhere")]),
            (t("orders"), vec![t("users"), t("orders")]),
            // A cycle still lists each table once.
            (t("a"), vec![t("b")]),
            (t("b"), vec![t("a")]),
        ]);
        assert_eq!(
            super::by_references(&tables, &refs),
            ["users", "orders", "items", "a", "b"]
        );
    }

    /// Two related tables and a view, out to one file and back into an
    /// empty database (`a` and `b`).
    fn round_trip(
        a: &crate::db::Db,
        b: &crate::db::Db,
        schemas: [&str; 2],
        file: &std::path::Path,
    ) {
        let rt = crate::db::runtime();
        for sql in [
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name VARCHAR(50), ok BOOLEAN)",
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER, note VARCHAR(50), \
             FOREIGN KEY (user_id) REFERENCES users(id))",
            "CREATE VIEW names AS SELECT name FROM users",
            "INSERT INTO orders VALUES (8, NULL, NULL)",
        ] {
            rt.block_on(a.driver().exec(sql.into())).unwrap();
        }
        let tricky = a.dialect().literal("O'Brien; \\ x\n--y");
        for sql in [
            format!("INSERT INTO users VALUES (1, {tricky}, TRUE)"),
            "INSERT INTO orders VALUES (7, 1, 'n')".into(),
        ] {
            rt.block_on(a.driver().exec(sql)).unwrap();
        }
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let source = super::Source::Tables {
            schema: schemas[0].into(),
            all: Vec::new(),
            picked: names(&["names", "orders", "users"]),
            filter: None,
            views: names(&["names"]),
        };
        let opts = super::Options {
            format: Format::Sql,
            ..Default::default()
        };
        let n = rt
            .block_on(super::run_one_file(
                Some(a.clone()),
                source,
                opts,
                file.to_path_buf(),
            ))
            .unwrap();
        assert_eq!(n, 3);
        let sql = std::fs::read_to_string(file).unwrap();
        rt.block_on(b.driver().exec(sql.clone()))
            .unwrap_or_else(|e| panic!("{e}\n{sql}"));
        for t in ["users", "orders", "names"] {
            let rows = |d: &crate::db::Db, schema: &str| {
                rt.block_on(crate::objects::fetch_all_rows(d, schema, t, None))
                    .unwrap()
            };
            assert_eq!(rows(a, schemas[0]), rows(b, schemas[1]), "{t}\n{sql}");
        }
    }

    #[test]
    fn one_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("ramen-onefile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = |name: &str| {
            let mut c = crate::db::dev_default();
            c.engine = crate::engine::Engine::Sqlite;
            c.path = Some(dir.join(name).display().to_string());
            crate::db::runtime()
                .block_on(crate::drivers::connect(&c, String::new(), 0, String::new()))
                .unwrap()
        };
        round_trip(
            &open("a.db"),
            &open("b.db"),
            ["main"; 2],
            &dir.join("out.sql"),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_mysql_one_file_round_trips() {
        use crate::drivers::live;
        if !live::reachable(33306) {
            return;
        }
        let rt = crate::db::runtime();
        let open = |db: &str| {
            let c = live::conn(crate::engine::Engine::MySql, 33306, "root", db);
            rt.block_on(crate::drivers::connect(
                &c,
                c.host.clone(),
                c.port,
                "ramen".into(),
            ))
            .unwrap()
        };
        let admin = open("mysql");
        for db in ["ramen_dump_a", "ramen_dump_b"] {
            for sql in [
                format!("DROP DATABASE IF EXISTS {db}"),
                format!("CREATE DATABASE {db}"),
            ] {
                rt.block_on(admin.driver().exec(sql)).unwrap();
            }
        }
        let file = std::env::temp_dir().join(format!("ramen-dump-{}.sql", std::process::id()));
        round_trip(
            &open("ramen_dump_a"),
            &open("ramen_dump_b"),
            ["ramen_dump_a", "ramen_dump_b"],
            &file,
        );
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn json_keeps_null() {
        let cols = vec!["id".to_string(), "note".to_string()];
        let rows = vec![vec![json!(1), json!(null)]];
        let o = Options {
            format: Format::Json,
            null_empty: true,
            pretty: false,
            ..Options::default()
        };
        assert_eq!(
            render(&o, None, None, &cols, &rows),
            r#"[{"id":1,"note":null}]"#
        );
    }
}
