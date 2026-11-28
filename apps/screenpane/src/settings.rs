// SPDX-License-Identifier: AGPL-3.0-or-later
//! Saved settings: what the user chose last time (screen size and place, layout, keyboard layout, the Mac's host
//! and account name), in `~/.config/screenpane/settings.conf` as `key = value` lines. Never a password or any other
//! secret (AGENTS.md). A command-line option always wins over a saved value.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result};
use tracing::warn;

/// Keys that must never be saved, whatever a caller does.
const NEVER: [&str; 3] = ["password", "pass", "secret"];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings(BTreeMap<String, String>);

/// A saved Mac (bookmark): where, which account, and its connection options. Never a password.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    /// The name shown on the card (may be empty: the host is shown then).
    pub name: String,
    pub host: String,
    pub user: String,
    pub separate: bool,
    pub curtain: bool,
    pub dual: bool,
    pub dynamic_resolution: bool,
    pub audio: bool,
    pub mic: bool,
    /// Angle of the side screen in degrees; None is the arc.
    pub side_angle_deg: Option<f32>,
}

/// At most this many saved Macs.
pub const MAX_SERVERS: usize = 10;

impl Settings {
    /// `$XDG_CONFIG_HOME/screenpane/settings.conf`, else `~/.config/screenpane/settings.conf`.
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("screenpane").join("settings.conf"))
    }

    /// Reads the file; a missing file gives no settings. Bad lines are skipped.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                warn!("settings {}: {e}", path.display());
                Self::default()
            }
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut map = BTreeMap::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line.split_once('=') {
                Some((k, v)) if !k.trim().is_empty() && !NEVER.contains(&k.trim()) => {
                    map.insert(k.trim().to_owned(), v.trim().to_owned());
                }
                _ => warn!("settings line {}: not `key = value`", n + 1),
            }
        }
        Self(map)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from("# ScreenPane settings, written when the app ends. Command-line options win.\n");
        for (k, v) in &self.0 {
            out.push_str(&format!("{k} = {v}\n"));
        }
        out
    }

    pub fn get<T: FromStr>(&self, key: &str) -> Option<T> {
        let v = self.0.get(key)?;
        let parsed = v.parse().ok();
        if parsed.is_none() {
            warn!("settings: bad value for {key}: {v:?}");
        }
        parsed
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: &str, value: impl std::fmt::Display) {
        if NEVER.contains(&key) {
            return;
        }
        let v = value.to_string();
        if v.contains('\n') {
            return;
        }
        self.0.insert(key.to_owned(), v);
    }

    /// The saved Macs, newest first (`server.N.*` keys).
    pub fn servers(&self) -> Vec<Server> {
        let flag = |n: usize, k: &str, default: bool| self.get::<bool>(&format!("server.{n}.{k}")).unwrap_or(default);
        (0..MAX_SERVERS).map_while(|n| {
            let host = self.get_str(&format!("server.{n}.host"))?.to_owned();
            let user = self.get_str(&format!("server.{n}.user")).unwrap_or_default().to_owned();
            let name = self.get_str(&format!("server.{n}.name")).unwrap_or_default().to_owned();
            // "arc" (or missing) is None; get::<f32> would warn on "arc".
            let side_angle_deg = self.get_str(&format!("server.{n}.side_angle_deg"))
                .and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite());
            Some(Server { name, host, user, separate: flag(n, "separate", false), curtain: flag(n, "curtain", true),
                dual: flag(n, "dual", false), dynamic_resolution: flag(n, "dynamic_resolution", false),
                audio: flag(n, "audio", true), mic: flag(n, "mic", false), side_angle_deg })
        }).collect()
    }

    /// Replaces the saved Macs.
    pub fn set_servers(&mut self, list: &[Server]) {
        self.0.retain(|k, _| !k.starts_with("server."));
        for (n, s) in list.iter().take(MAX_SERVERS).enumerate() {
            self.set(&format!("server.{n}.host"), &s.host);
            self.set(&format!("server.{n}.user"), &s.user);
            self.set(&format!("server.{n}.separate"), s.separate);
            self.set(&format!("server.{n}.curtain"), s.curtain);
            self.set(&format!("server.{n}.dual"), s.dual);
            self.set(&format!("server.{n}.dynamic_resolution"), s.dynamic_resolution);
            self.set(&format!("server.{n}.audio"), s.audio);
            self.set(&format!("server.{n}.name"), &s.name);
            self.set(&format!("server.{n}.mic"), s.mic);
            self.set(&format!("server.{n}.side_angle_deg"),
                s.side_angle_deg.map_or("arc".to_owned(), |d| format!("{d:.0}")));
        }
    }

    /// Writes the file (a temporary file, then a rename, so a crash never leaves half a file).
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let tmp = path.with_extension("conf.tmp");
        std::fs::write(&tmp, self.to_text()).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_bad_lines() {
        let mut s = Settings::default();
        s.set("width_m", 1.25f32);
        s.set("layout", "dual");
        let text = s.to_text();
        let back = Settings::parse(&format!("{text}\nnot a setting\n# comment\n = x\n"));
        assert_eq!(back, s);
        assert_eq!(back.get::<f32>("width_m"), Some(1.25));
        assert_eq!(back.get_str("layout"), Some("dual"));
        assert_eq!(back.get::<f32>("layout"), None, "bad value");
        assert_eq!(back.get::<f32>("missing"), None);
    }

    #[test]
    fn never_keeps_a_password() {
        let mut s = Settings::default();
        s.set("password", "hunter2");
        s.set("note", "two\nlines");
        assert!(s.to_text().lines().all(|l| l.starts_with('#')), "{}", s.to_text());
        assert_eq!(Settings::parse("password = x\nuser = me\n").get_str("password"), None);
    }

    #[test]
    fn saves_and_loads_a_file() {
        let dir = std::env::temp_dir().join(format!("screenpane-settings-{}", std::process::id()));
        let path = dir.join("settings.conf");
        assert_eq!(Settings::load(&path), Settings::default(), "missing file: no settings");
        let mut s = Settings::default();
        s.set("distance_m", 2.0f32);
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saved_macs_newest_first() {
        let mac = |host: &str| Server { name: format!("Mac {host}"), mic: true, side_angle_deg: Some(30.0),
            host: host.into(), user: "me".into(), separate: false, curtain: false,
            dual: true, dynamic_resolution: false, audio: true };
        let mut s = Settings::default();
        s.set_servers(&[mac("a.local"), mac("b.local")]);
        let back = Settings::parse(&s.to_text());
        assert_eq!(back.servers(), vec![mac("a.local"), mac("b.local")]);
        s.set_servers(&[mac("b.local")]);
        assert_eq!(s.servers(), vec![mac("b.local")], "old entries are removed");
        assert!(!s.to_text().contains("a.local"));
        s.set_servers(&[Server { side_angle_deg: None, mic: false, ..mac("c.local") }]);
        let back = Settings::parse(&s.to_text()).servers();
        assert_eq!(back[0].side_angle_deg, None, "arc");
        assert!(s.to_text().contains("server.0.side_angle_deg = arc"));
        assert!(!back[0].mic);
    }
}
