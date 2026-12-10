use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn default_language() -> String {
    "auto".into()
}

fn default_true() -> bool {
    true
}

fn default_whitelist() -> Vec<String> {
    vec![
        "obs64.exe".into(),
        "obs.exe".into(),
        "discord.exe".into(),
        "devenv.exe".into(),
        "code.exe".into(),
        "steam.exe".into(),
    ]
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AppConfig {
    pub threshold_enabled: bool,
    pub threshold_pct: f64,
    pub timer_enabled: bool,
    pub timer_minutes: u64,
    pub notify_on_clean: bool,
    #[serde(default = "default_true")]
    pub hotkey_enabled: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub always_on_top: bool,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_whitelist")]
    pub whitelist: Vec<String>,
    /// Old text files have been imported into the shared exclusion list.
    #[serde(default)]
    pub whitelist_migrated: bool,
}

pub type TrayConfig = AppConfig;

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            threshold_enabled: false,
            threshold_pct: 80.0,
            timer_enabled: false,
            timer_minutes: 30,
            notify_on_clean: true,
            hotkey_enabled: true,
            autostart: false,
            always_on_top: false,
            language: default_language(),
            whitelist: default_whitelist(),
            whitelist_migrated: false,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".config/memreduct/config.json")
    }

    pub fn legacy_tray_config_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".config/memreduct/tray_config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        let legacy_path = Self::legacy_tray_config_path();

        let mut cfg = Self::read_config(&path, &path)
            .or_else(|| Self::read_config(&legacy_path, &path))
            .unwrap_or_default();

        if let Err(err) = cfg.include_legacy_whitelist(&path) {
            tracing::warn!("Could not read the legacy process exclusions: {err}");
        }
        // Sync with actual OS autostart state
        cfg.autostart = is_autostart_enabled();
        cfg
    }

    /// A malformed file is preserved as `.broken` instead of silently being
    /// treated as defaults; otherwise the next save would fail on the same
    /// unparseable file with no way for the user to recover.
    fn read_config(path: &Path, primary_path: &Path) -> Option<Self> {
        let content = fs::read_to_string(path).ok()?;
        match serde_json::from_str(&content) {
            Ok(cfg) => Some(cfg),
            Err(err) => {
                tracing::warn!("Ignoring malformed configuration {}: {err}", path.display());
                match Self::lock_config(primary_path) {
                    Ok(_lock) => {
                        // A writer might have replaced the file since the first read.
                        let current = fs::read_to_string(path).ok()?;
                        if let Ok(cfg) = serde_json::from_str(&current) {
                            return Some(cfg);
                        }
                        if let Err(err) = Self::quarantine_config(path) {
                            tracing::warn!("Could not quarantine {}: {err}", path.display());
                        }
                    }
                    Err(err) => {
                        tracing::warn!("Could not lock configuration for quarantine: {err}")
                    }
                }
                None
            }
        }
    }

    fn quarantine_config(path: &Path) -> io::Result<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let prefix = format!(
            "{}.broken.",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut broken = tempfile::Builder::new()
            .prefix(&prefix)
            .tempfile_in(parent)?
            .into_temp_path();
        fs::rename(path, &broken)?;
        broken.disable_cleanup(true);
        Ok(())
    }

    fn lock_config(path: &Path) -> io::Result<fs::File> {
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    fn atomic_write(path: &Path, content: &str) -> io::Result<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(content.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }

    fn include_legacy_whitelist(&mut self, config_path: &Path) -> io::Result<()> {
        if self.whitelist_migrated {
            return Ok(());
        }

        let exe_whitelist = std::env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name("whitelist.txt"));
        let user_whitelist = config_path.with_file_name("whitelist.txt");
        let mut read_error = None;
        for path in std::iter::once(user_whitelist).chain(exe_whitelist) {
            let content = match fs::read_to_string(&path) {
                Ok(content) => content,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => {
                    read_error.get_or_insert_with(|| {
                        io::Error::new(err.kind(), format!("{}: {err}", path.display()))
                    });
                    continue;
                }
            };
            for name in content.lines().map(str::trim) {
                if !name.is_empty() && !name.starts_with('#') {
                    let name = name.to_lowercase();
                    if !self.whitelist.contains(&name) {
                        self.whitelist.push(name);
                    }
                }
            }
        }
        read_error.map_or(Ok(()), Err)
    }

    pub fn save_changes(&mut self, before: &Self) -> Result<(), Box<dyn std::error::Error>> {
        *self = Self::write_changes(
            &Self::config_path(),
            &Self::legacy_tray_config_path(),
            before,
            self,
            set_autostart,
        )?;
        self.autostart = is_autostart_enabled();
        Ok(())
    }

    fn write_changes(
        path: &Path,
        legacy_path: &Path,
        before: &Self,
        edited: &Self,
        apply_autostart: impl FnOnce(bool) -> Result<(), Box<dyn std::error::Error>>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let _lock = Self::lock_config(path)?;
        let mut latest: Self = match fs::read_to_string(path) {
            Ok(content) => serde_json::from_str(&content)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                match fs::read_to_string(legacy_path) {
                    Ok(content) => serde_json::from_str(&content)?,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => Self::default(),
                    Err(err) => return Err(err.into()),
                }
            }
            Err(err) => return Err(err.into()),
        };
        match latest.include_legacy_whitelist(path) {
            Ok(()) => latest.whitelist_migrated = true,
            Err(err) => tracing::warn!("Could not read the legacy process exclusions: {err}"),
        }
        if edited.whitelist != before.whitelist {
            latest
                .whitelist
                .retain(|name| !before.whitelist.contains(name) || edited.whitelist.contains(name));
            for name in &edited.whitelist {
                if !before.whitelist.contains(name) && !latest.whitelist.contains(name) {
                    latest.whitelist.push(name.clone());
                }
            }
        }
        macro_rules! merge {
            ($($field:ident),+ $(,)?) => {
                $(if edited.$field != before.$field {
                    Clone::clone_from(&mut latest.$field, &edited.$field);
                })+
            };
        }
        merge!(
            threshold_enabled,
            threshold_pct,
            timer_enabled,
            timer_minutes,
            notify_on_clean,
            hotkey_enabled,
            autostart,
            always_on_top,
            language,
        );
        let json = serde_json::to_string_pretty(&latest)?;
        Self::atomic_write(path, &json)?;
        if edited.autostart != before.autostart
            && let Err(err) = apply_autostart(edited.autostart)
        {
            // The file was already persisted, so restore the old value there
            // instead of leaving the UI and the OS in disagreement.
            let mut rollback = latest;
            rollback.autostart = before.autostart;
            if let Ok(json) = serde_json::to_string_pretty(&rollback) {
                let _ = Self::atomic_write(path, &json);
            }
            return Err(err);
        }
        if let Err(err) = Self::atomic_write(legacy_path, &json) {
            tracing::warn!("Could not update legacy configuration: {err}");
        }
        Ok(latest)
    }

    pub fn edit(&mut self, change: impl FnOnce(&mut Self)) -> bool {
        let before = self.clone();
        change(self);
        if let Err(err) = self.save_changes(&before) {
            *self = before;
            tracing::warn!("Could not save configuration: {err}");
            return false;
        }
        true
    }

    pub fn set_threshold(&mut self, pct: Option<f64>) {
        self.edit(|cfg| {
            cfg.threshold_enabled = pct.is_some();
            if let Some(pct) = pct {
                cfg.threshold_pct = pct;
            }
        });
    }

    pub fn set_timer(&mut self, minutes: Option<u64>) {
        self.edit(|cfg| {
            cfg.timer_enabled = minutes.is_some();
            if let Some(minutes) = minutes {
                cfg.timer_minutes = minutes;
            }
        });
    }

    pub fn is_russian(&self) -> bool {
        match self.language.to_lowercase().as_str() {
            "ru" => true,
            "en" => false,
            _ => std::env::var("LANG")
                .or_else(|_| std::env::var("LC_ALL"))
                .map(|l| l.to_lowercase().starts_with("ru"))
                .unwrap_or(false),
        }
    }
}

pub fn tr<'a>(is_ru: bool, ru_text: &'a str, en_text: &'a str) -> &'a str {
    if is_ru { ru_text } else { en_text }
}

// ---------------------------------------------------------------------------
// Cross-platform autostart helpers
// ---------------------------------------------------------------------------

pub fn is_autostart_enabled() -> bool {
    if let Ok(home) = std::env::var("HOME") {
        let user_file = PathBuf::from(home).join(".config/autostart/memreduct-tray.desktop");
        if user_file.exists()
            && let Ok(content) = fs::read_to_string(&user_file)
        {
            if content.contains("Hidden=true")
                || content.contains("X-GNOME-Autostart-enabled=false")
            {
                return false;
            }
            if content.contains("Exec=") {
                return true;
            }
        }
    }
    // If no user override file exists, check system-wide autostart
    PathBuf::from("/etc/xdg/autostart/memreduct-tray.desktop").exists()
}

pub fn set_autostart(enable: bool) -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let autostart_dir = PathBuf::from(home).join(".config/autostart");
    fs::create_dir_all(&autostart_dir)?;
    let desktop_file = autostart_dir.join("memreduct-tray.desktop");

    if enable {
        let content = "[Desktop Entry]\nType=Application\nName=Mem Reduct Tray\nComment=System Memory Monitor & Cleaner Indicator\nExec=memreduct-tray\nIcon=memreduct\nTerminal=false\nCategories=System;Monitor;\nX-GNOME-Autostart-enabled=true\n";
        fs::write(desktop_file, content)?;
    } else {
        // According to XDG Autostart Specification, to disable a system-wide or user autostart entry:
        let content = "[Desktop Entry]\nType=Application\nName=Mem Reduct Tray\nExec=memreduct-tray\nHidden=true\nX-GNOME-Autostart-enabled=false\n";
        fs::write(desktop_file, content)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_a_stale_snapshot_preserves_unrelated_fields_from_another_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let legacy = dir.path().join("tray_config.json");
        let before = AppConfig::default();
        let mut tray = before.clone();
        let mut gui = before.clone();
        tray.threshold_pct = 65.0;
        tray.threshold_enabled = true;
        gui.language = "ru".into();
        let unexpected_autostart = |_| panic!("unrelated edits must not modify OS autostart");
        AppConfig::write_changes(&path, &legacy, &before, &tray, unexpected_autostart).unwrap();
        let result =
            AppConfig::write_changes(&path, &legacy, &before, &gui, unexpected_autostart).unwrap();
        assert!(result.threshold_enabled);
        assert_eq!(result.threshold_pct, 65.0);
        assert_eq!(result.language, "ru");
    }

    #[test]
    fn legacy_exclusions_are_imported_once_and_removal_survives_a_stale_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let legacy = dir.path().join("tray_config.json");
        fs::write(dir.path().join("whitelist.txt"), "# comment\nCustom.EXE\n").unwrap();

        let mut before = AppConfig::default();
        before.include_legacy_whitelist(&path).unwrap();
        assert!(before.whitelist.contains(&"custom.exe".into()));

        let mut cli = before.clone();
        cli.whitelist.retain(|name| name != "custom.exe");
        AppConfig::write_changes(&path, &legacy, &before, &cli, |_| Ok(())).unwrap();

        let mut gui = before.clone();
        gui.whitelist.push("another.exe".into());
        let mut saved =
            AppConfig::write_changes(&path, &legacy, &before, &gui, |_| Ok(())).unwrap();
        saved.include_legacy_whitelist(&path).unwrap();
        assert!(!saved.whitelist.contains(&"custom.exe".into()));
        assert!(saved.whitelist.contains(&"another.exe".into()));
    }

    #[test]
    fn repeated_malformed_configs_are_preserved_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tray_config.json");
        for content in ["{first", "{second"] {
            fs::write(&path, content).unwrap();
            assert!(AppConfig::read_config(&path, &path).is_none());
            assert!(!path.exists());
        }
        let mut quarantined: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("tray_config.json.broken.")
            })
            .map(|path| fs::read_to_string(path).unwrap())
            .collect();
        quarantined.sort();
        assert_eq!(quarantined, ["{first", "{second"]);
    }

    #[test]
    fn unreadable_legacy_exclusions_do_not_block_settings_or_a_later_import() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let legacy = dir.path().join("tray_config.json");
        let whitelist = dir.path().join("whitelist.txt");
        fs::write(&whitelist, [0xff]).unwrap();
        let before = AppConfig::default();
        let edited = AppConfig {
            language: "ru".into(),
            ..before.clone()
        };
        let saved = AppConfig::write_changes(&path, &legacy, &before, &edited, |_| Ok(())).unwrap();
        assert_eq!(saved.language, "ru");
        assert!(!saved.whitelist_migrated);

        fs::write(&whitelist, "Recovered.exe\n").unwrap();
        let imported =
            AppConfig::write_changes(&path, &legacy, &saved, &saved, |_| Ok(())).unwrap();
        assert!(imported.whitelist_migrated);
        assert!(imported.whitelist.contains(&"recovered.exe".into()));
    }

    #[test]
    fn a_broken_config_is_not_overwritten_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let legacy = dir.path().join("tray_config.json");
        fs::write(&path, "{broken").unwrap();
        let before = AppConfig::default();
        let edited = AppConfig {
            language: "ru".into(),
            ..before.clone()
        };
        assert!(AppConfig::write_changes(&path, &legacy, &before, &edited, |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "{broken");
    }
}
