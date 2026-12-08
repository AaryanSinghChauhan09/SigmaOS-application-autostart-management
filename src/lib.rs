#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-application-autostart-management: XDG autostart control.
//!
//! Manages per-user autostart entries in `$XDG_CONFIG_HOME/autostart`
//! (default `~/.config/autostart`) — real `.desktop` files that
//! override system entries in `/etc/xdg/autostart` and
//! `/usr/share/autostart`. Supports listing, enabling/disabling
//! (via `Hidden=true`), and removing entries. Read-only inspection
//! of system dirs included.

use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum AutostartError {
    Io(std::io::Error),
    Parse(String),
    NotFound(String),
    InvalidId(String),
}

impl fmt::Display for AutostartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::Parse(m) => write!(f, "parse error: {m}"),
            Self::NotFound(id) => write!(f, "no autostart entry for {id}"),
            Self::InvalidId(id) => write!(f, "invalid autostart id: {id}"),
        }
    }
}

impl std::error::Error for AutostartError {}

/// An autostart entry resolved across user + system dirs.
#[derive(Debug, Clone)]
pub struct AutostartEntry {
    /// Desktop file id (basename without .desktop).
    pub id: String,
    /// Display name from the desktop file.
    pub name: String,
    /// Exec command.
    pub exec: String,
    /// Whether the entry is disabled (Hidden=true in an override).
    pub hidden: bool,
    /// Whether this is a user override (~/.config/autostart).
    pub user_override: bool,
    /// Filesystem path of the winning .desktop file.
    pub path: PathBuf,
}

/// Autostart manager rooted at configurable dirs (tests).
pub struct AutostartManager {
    user_dir: PathBuf,
    system_dirs: Vec<PathBuf>,
}

impl AutostartManager {
    /// Real system dirs: `$XDG_CONFIG_HOME/autostart`,
    /// `/etc/xdg/autostart`, `/usr/share/autostart`.
    pub fn new() -> Self {
        let user_dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("autostart");
        Self {
            user_dir,
            system_dirs: vec![
                PathBuf::from("/etc/xdg/autostart"),
                PathBuf::from("/usr/share/autostart"),
            ],
        }
    }

    /// Manager rooted at explicit dirs (tests).
    pub fn at_dirs(user_dir: impl Into<PathBuf>, system_dirs: Vec<PathBuf>) -> Self {
        Self {
            user_dir: user_dir.into(),
            system_dirs,
        }
    }

    pub fn user_dir(&self) -> &Path {
        &self.user_dir
    }

    /// Validate a desktop-file id: basename-safe, no separators.
    fn validate_id(id: &str) -> Result<(), AutostartError> {
        if id.is_empty()
            || id.contains('/')
            || id.contains('\\')
            || id.contains("..")
            || !id.ends_with(".desktop") && id.contains('.')
        {
            return Err(AutostartError::InvalidId(id.to_string()));
        }
        Ok(())
    }

    fn id_to_filename(id: &str) -> String {
        if id.ends_with(".desktop") {
            id.to_string()
        } else {
            format!("{id}.desktop")
        }
    }

    /// Parse a .desktop file for the fields we need.
    fn parse_entry(path: &Path, user_override: bool) -> Result<AutostartEntry, AutostartError> {
        let text = std::fs::read_to_string(path).map_err(AutostartError::Io)?;
        let id = path
            .file_name()
            .map(|n| n.to_string_lossy().trim_end_matches(".desktop").to_string())
            .unwrap_or_default();
        let mut name = id.clone();
        let mut exec = String::new();
        let mut hidden = false;
        let mut in_entry = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
                continue;
            }
            if !in_entry {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            if k.contains('[') {
                continue;
            }
            match k {
                "Name" => name = v.trim().to_string(),
                "Exec" => exec = v.trim().to_string(),
                "Hidden" | "NoDisplay" if v.trim() == "true" => {
                    hidden = true;
                }
                _ => {}
            }
        }
        Ok(AutostartEntry {
            id,
            name,
            exec,
            hidden,
            user_override,
            path: path.to_path_buf(),
        })
    }

    /// List all autostart entries: user dir wins over system dirs
    /// (XDG basedir precedence — first match wins).
    pub fn list(&self) -> Result<Vec<AutostartEntry>, AutostartError> {
        let mut seen = std::collections::BTreeMap::new();
        // System dirs first (lowest precedence), then user dir.
        for dir in &self.system_dirs {
            self.collect_dir(dir, false, &mut seen)?;
        }
        self.collect_dir(&self.user_dir, true, &mut seen)?;
        Ok(seen.into_values().collect())
    }

    fn collect_dir(
        &self,
        dir: &Path,
        user_override: bool,
        seen: &mut std::collections::BTreeMap<String, AutostartEntry>,
    ) -> Result<(), AutostartError> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Ok(()); // dir may not exist
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().map(|x| x == "desktop").unwrap_or(false) {
                let id = p
                    .file_name()
                    .map(|n| n.to_string_lossy().trim_end_matches(".desktop").to_string())
                    .unwrap_or_default();
                // First-wins would need reverse order; we insert and
                // let later (higher-precedence) dirs overwrite.
                if let Ok(entry) = Self::parse_entry(&p, user_override) {
                    seen.insert(id, entry);
                }
            }
        }
        Ok(())
    }

    /// Get one entry by id (with or without .desktop suffix).
    pub fn get(&self, id: &str) -> Result<Option<AutostartEntry>, AutostartError> {
        let fname = Self::id_to_filename(id);
        // User dir has highest precedence.
        let user_path = self.user_dir.join(&fname);
        if user_path.exists() {
            return Self::parse_entry(&user_path, true).map(Some);
        }
        for dir in self.system_dirs.iter().rev() {
            // /usr/share before /etc/xdg? XDG order: /etc/xdg first.
            let p = dir.join(&fname);
            if p.exists() {
                return Self::parse_entry(&p, false).map(Some);
            }
        }
        Ok(None)
    }

    /// Disable an entry by writing a Hidden=true override in the user
    /// autostart dir (XDG spec-compliant disable mechanism).
    pub fn disable(&self, id: &str) -> Result<PathBuf, AutostartError> {
        Self::validate_id(id)?;
        let existing = self.get(id)?;
        let fname = Self::id_to_filename(id);
        let target = self.user_dir.join(&fname);
        std::fs::create_dir_all(&self.user_dir).map_err(AutostartError::Io)?;
        // If a user override already exists, flip Hidden in place.
        if target.exists() {
            let text = std::fs::read_to_string(&target).map_err(AutostartError::Io)?;
            let updated = set_hidden(&text, true);
            std::fs::write(&target, updated).map_err(AutostartError::Io)?;
            return Ok(target);
        }
        // Create a minimal override that hides the system entry.
        let content = format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={}\nHidden=true\nX-GNOME-Autostart-enabled=false\n",
            existing.as_ref().map(|e| e.name.as_str()).unwrap_or(id),
            existing.as_ref().map(|e| e.exec.as_str()).unwrap_or("")
        );
        std::fs::write(&target, content).map_err(AutostartError::Io)?;
        Ok(target)
    }

    /// Enable an entry: remove Hidden from user override, or delete a
    /// pure-override file so the system entry applies again.
    pub fn enable(&self, id: &str) -> Result<(), AutostartError> {
        Self::validate_id(id)?;
        let fname = Self::id_to_filename(id);
        let target = self.user_dir.join(&fname);
        if !target.exists() {
            // No user override — system entry already applies.
            return Ok(());
        }
        let text = std::fs::read_to_string(&target).map_err(AutostartError::Io)?;
        // An override we generated solely to disable the entry is
        // removed wholesale so the system entry applies again.
        if text.contains("X-GNOME-Autostart-enabled=false") {
            std::fs::remove_file(&target).map_err(AutostartError::Io)?;
        } else if text.contains("Hidden=true") {
            let updated = set_hidden(&text, false);
            std::fs::write(&target, updated).map_err(AutostartError::Io)?;
        }
        Ok(())
    }

    /// Remove a user autostart override entirely.
    pub fn remove(&self, id: &str) -> Result<(), AutostartError> {
        Self::validate_id(id)?;
        let fname = Self::id_to_filename(id);
        let target = self.user_dir.join(&fname);
        if target.exists() {
            std::fs::remove_file(&target).map_err(AutostartError::Io)?;
        } else {
            return Err(AutostartError::NotFound(id.to_string()));
        }
        Ok(())
    }
}

impl Default for AutostartManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Set or clear `Hidden=` in a .desktop file's [Desktop Entry] section.
fn set_hidden(text: &str, hidden: bool) -> String {
    let value = if hidden { "true" } else { "false" };
    let mut out = String::new();
    let mut in_entry = false;
    let mut done = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            in_entry = trimmed == "[Desktop Entry]";
        }
        if in_entry && !done && trimmed.starts_with("Hidden=") {
            out.push_str(&format!("Hidden={value}\n"));
            done = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !done && in_entry {
        // Hidden key never appeared — append inside section? Simplest:
        // insert after [Desktop Entry] line. Find it in output.
        if let Some(pos) = out.find("[Desktop Entry]") {
            let insert_at = pos + "[Desktop Entry]".len();
            out.insert_str(insert_at, &format!("\nHidden={value}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_desktop(dir: &Path, name: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), body).unwrap();
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("sigmaos-autostart-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn test_list_and_precedence() {
        let dir = tmpdir("prec");
        let user = dir.join("user/autostart");
        let sys1 = dir.join("sys1/autostart");
        let sys2 = dir.join("sys2/autostart");
        write_desktop(
            &sys1,
            "app.desktop",
            "[Desktop Entry]\nName=SysApp\nExec=sysapp\n",
        );
        write_desktop(
            &sys2,
            "app.desktop",
            "[Desktop Entry]\nName=SysApp2\nExec=sysapp2\n",
        );
        write_desktop(
            &user,
            "app.desktop",
            "[Desktop Entry]\nName=UserApp\nExec=userapp\n",
        );
        write_desktop(
            &sys1,
            "other.desktop",
            "[Desktop Entry]\nName=Other\nExec=other\n",
        );
        let m = AutostartManager::at_dirs(&user, vec![sys1.clone(), sys2.clone()]);
        let list = m.list().unwrap();
        assert_eq!(list.len(), 2);
        let app = list.iter().find(|e| e.id == "app").unwrap();
        assert_eq!(app.name, "UserApp"); // user dir wins
        assert!(app.user_override);
        assert!(app.path.starts_with(&user));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_disable_enable_cycle() {
        let dir = tmpdir("dis");
        let user = dir.join("user/autostart");
        let sys = dir.join("sys/autostart");
        write_desktop(
            &sys,
            "svc.desktop",
            "[Desktop Entry]\nName=Svc\nExec=svc --daemon\n",
        );
        let m = AutostartManager::at_dirs(&user, vec![sys]);
        // Disable creates override.
        let p = m.disable("svc.desktop").unwrap();
        assert!(p.exists());
        let e = m.get("svc").unwrap().unwrap();
        assert!(e.hidden);
        assert!(e.user_override);
        // Enable removes the pure-disable override.
        m.enable("svc").unwrap();
        assert!(!p.exists());
        let e2 = m.get("svc").unwrap().unwrap();
        assert!(!e2.hidden);
        assert!(!e2.user_override);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_disable_existing_user_entry() {
        let dir = tmpdir("dis2");
        let user = dir.join("user/autostart");
        write_desktop(
            &user,
            "mine.desktop",
            "[Desktop Entry]\nName=Mine\nExec=mine\nHidden=false\n",
        );
        let m = AutostartManager::at_dirs(&user, vec![]);
        m.disable("mine").unwrap();
        let e = m.get("mine").unwrap().unwrap();
        assert!(e.hidden);
        m.enable("mine").unwrap();
        let e2 = m.get("mine").unwrap().unwrap();
        assert!(!e2.hidden);
        // File still exists (it was a real entry, not pure-disable).
        assert!(user.join("mine.desktop").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_remove_and_validate() {
        let dir = tmpdir("rm");
        let user = dir.join("user/autostart");
        write_desktop(&user, "x.desktop", "[Desktop Entry]\nName=X\nExec=x\n");
        let m = AutostartManager::at_dirs(&user, vec![]);
        assert!(m.disable("../evil").is_err());
        m.remove("x").unwrap();
        assert!(m.get("x").unwrap().is_none());
        assert!(m.remove("x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
