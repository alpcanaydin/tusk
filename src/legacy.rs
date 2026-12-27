//! The names this app had before: Tusk (until 0.2.1) and Veri. Everything
//! that carries an older installation over is here: data folder, saved
//! secrets, environment variables, chats and the app's own file name.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Keychain services of older versions, newest first: (passwords, SSH secrets).
pub const PASSWORD_SERVICES: [&str; 2] = ["tusk-postgres", "veri-postgres"];
pub const SSH_SERVICES: [&str; 2] = ["tusk-ssh", "veri-ssh"];

/// `RAMEN_<name>`, or the variable's older `TUSK_<name>`.
pub fn env(name: &str) -> Option<OsString> {
    std::env::var_os(format!("RAMEN_{name}")).or_else(|| std::env::var_os(format!("TUSK_{name}")))
}

/// Bring the data folder of an older version to `dir`, once. Tusk's is moved
/// whole (agents, settings, history); Veri's files are copied.
pub fn migrate_data(base: &Path, dir: &Path) {
    if dir.exists() {
        return;
    }
    let tusk = base.join("tusk");
    if tusk.is_dir() && std::fs::rename(&tusk, dir).is_ok() {
        return;
    }
    // Couldn't be moved: copy the files, and leave the folder where it is.
    let Some(old) = [tusk, base.join("veri")].into_iter().find(|d| d.is_dir()) else {
        return;
    };
    let _ = std::fs::create_dir_all(dir);
    for e in std::fs::read_dir(&old).into_iter().flatten().flatten() {
        if e.path().is_file() {
            let _ = std::fs::copy(e.path(), dir.join(e.file_name()));
        }
    }
}

/// Where agents kept the chats of an older version: they list and reopen a
/// chat by its folder.
pub fn chat_folder(current: &Path) -> Option<PathBuf> {
    let base = dirs::data_dir()?;
    current
        .starts_with(base.join("ramen"))
        .then(|| base.join("tusk/agents/workspace"))
}

/// The URI of the database context older versions sent with each prompt; it
/// comes back when one of their chats is reopened.
pub const CONTEXT_URI: &str = "tusk://context";

/// A theme name from older settings.
pub fn theme(name: &str) -> String {
    match name.strip_prefix("Tusk ") {
        Some(kind) => format!("Ramen {kind}"),
        None => name.to_string(),
    }
}

/// The in-app updater replaces an app where it stands, so an update from
/// 0.2.1 is still called `Tusk.app` in Finder and the Dock. Rename it and
/// start again from there. A Homebrew install is left alone: `brew upgrade`
/// looks for the old file and puts `Ramen.app` in its place itself.
#[cfg(target_os = "macos")]
pub fn rename_bundle() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(app) = exe.ancestors().nth(3) else {
        return;
    };
    let homebrew = ["/opt/homebrew", "/usr/local"]
        .iter()
        .any(|p| Path::new(p).join("Caskroom/tusk").exists());
    if homebrew {
        return;
    }
    if let Some(new) = renamed(app) {
        let mut open = std::process::Command::new("/usr/bin/open");
        // `open` doesn't hand on the environment: keep a separate profile.
        if let Some(dir) = env("DATA_DIR") {
            let mut var = OsString::from("RAMEN_DATA_DIR=");
            var.push(dir);
            open.arg("--env").arg(var);
        }
        let started = open.arg("-n").arg(&new).status();
        if started.is_ok_and(|s| s.success()) {
            std::process::exit(0);
        }
        let _ = std::fs::rename(&new, app);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn rename_bundle() {}

/// Rename `…/Tusk.app` to `…/Ramen.app` unless something is there already.
#[cfg(target_os = "macos")]
fn renamed(app: &Path) -> Option<PathBuf> {
    let new = app.with_file_name("Ramen.app");
    if app.file_name()? != "Tusk.app" || new.exists() {
        return None;
    }
    std::fs::rename(app, &new).ok().map(|()| new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ramen-legacy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn data_folder_moves_once() {
        let base = temp("data");
        std::fs::create_dir_all(base.join("tusk/agents/workspace")).unwrap();
        std::fs::write(base.join("tusk/connections.json"), "[1]").unwrap();
        let dir = base.join("ramen");
        migrate_data(&base, &dir);
        assert!(dir.join("agents/workspace").is_dir());
        assert_eq!(
            std::fs::read_to_string(dir.join("connections.json")).unwrap(),
            "[1]"
        );
        assert!(!base.join("tusk").exists());
        // An older copy started again later doesn't replace what's there.
        std::fs::create_dir_all(base.join("tusk")).unwrap();
        std::fs::write(base.join("tusk/connections.json"), "[2]").unwrap();
        migrate_data(&base, &dir);
        assert_eq!(
            std::fs::read_to_string(dir.join("connections.json")).unwrap(),
            "[1]"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn theme_names() {
        assert_eq!(theme("Tusk Dark"), "Ramen Dark");
        assert_eq!(theme("Tokyo Night"), "Tokyo Night");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bundle_is_renamed_only_into_a_free_name() {
        let d = temp("bundle");
        let app = d.join("Tusk.app");
        std::fs::create_dir_all(&app).unwrap();
        assert_eq!(renamed(&app), Some(d.join("Ramen.app")));
        std::fs::create_dir_all(&app).unwrap();
        assert_eq!(renamed(&app), None);
        assert_eq!(renamed(&d.join("Ramen.app")), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
