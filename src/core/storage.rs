//! User settings and crash-recovery drafts stored in the application's private
//! data directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::core::fileio::{
    Eol, atomic_write_private, ensure_private_dir, hash_bytes,
};

pub const SETTINGS_FILE: &str = "settings.json";
pub const RECOVERY_DIR: &str = "recovery";
pub const DRAFT_MAX_AGE_SECONDS: u64 = 30 * 24 * 60 * 60;
pub const MIN_FONT_SIZE: f64 = 12.0;
pub const MAX_FONT_SIZE: f64 = 24.0;
pub const DEFAULT_EDITOR_FONT_SIZE: f64 = 15.0;
pub const DEFAULT_PREVIEW_FONT_SIZE: f64 = 16.0;

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub data_dir: PathBuf,
}

impl AppPaths {
    /// `TIEMO_DATA_DIR` exists for tests and development; production uses
    /// `~/Library/Application Support/Tiemo/`.
    pub fn from_env() -> Self {
        if let Some(custom) = std::env::var_os("TIEMO_DATA_DIR") {
            return Self {
                data_dir: PathBuf::from(custom),
            };
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            data_dir: home
                .join("Library")
                .join("Application Support")
                .join("Tiemo"),
        }
    }

    #[cfg(test)]
    pub fn at(dir: PathBuf) -> Self {
        Self { data_dir: dir }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.data_dir.join(SETTINGS_FILE)
    }

    pub fn recovery_dir(&self) -> PathBuf {
        self.data_dir.join(RECOVERY_DIR)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }
}

fn default_theme() -> ThemeChoice {
    ThemeChoice::System
}
fn default_editor_font_size() -> f64 {
    DEFAULT_EDITOR_FONT_SIZE
}
fn default_preview_font_size() -> f64 {
    DEFAULT_PREVIEW_FONT_SIZE
}
fn default_remote_images() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub editor_font_size: f64,
    pub preview_font_size: f64,
    pub remote_images: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            editor_font_size: default_editor_font_size(),
            preview_font_size: default_preview_font_size(),
            remote_images: default_remote_images(),
        }
    }
}

impl Settings {
    pub fn clamped(mut self) -> Self {
        self.editor_font_size = self
            .editor_font_size
            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.preview_font_size = self
            .preview_font_size
            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self
    }

    pub fn load(paths: &AppPaths) -> SettingsLoad {
        let path = paths.settings_file();
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Settings>(&text) {
                Ok(settings) => SettingsLoad {
                    settings: settings.clamped(),
                    warning: None,
                },
                Err(err) => SettingsLoad {
                    settings: Settings::default(),
                    warning: Some(format!(
                        "设置文件无法解析，已恢复默认设置（{err}）。原文件：{}",
                        path.display()
                    )),
                },
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => SettingsLoad {
                settings: Settings::default(),
                warning: None,
            },
            Err(err) => SettingsLoad {
                settings: Settings::default(),
                warning: Some(format!(
                    "无法读取设置文件，已使用默认设置（{err}）。"
                )),
            },
        }
    }

    pub fn save(&self, paths: &AppPaths) -> Result<(), String> {
        ensure_private_dir(&paths.data_dir)?;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|err| format!("无法序列化设置：{err}"))?;
        atomic_write_private(&paths.settings_file(), &bytes)
    }
}

#[derive(Clone, Debug)]
pub struct SettingsLoad {
    pub settings: Settings,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecoveryDraft {
    pub version: u32,
    pub original_path: Option<String>,
    pub saved_at: u64,
    pub content: String,
    pub base_hash: Option<u64>,
    pub bom: bool,
    pub eol: Eol,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Clone, Debug)]
pub struct StoredDraft {
    pub id: String,
    pub file: PathBuf,
    pub draft: RecoveryDraft,
}

impl StoredDraft {
    pub fn display_path(&self) -> String {
        match &self.draft.original_path {
            Some(path) => path.clone(),
            None => "未命名文档".to_owned(),
        }
    }

    pub fn age_seconds(&self, now: u64) -> u64 {
        now.saturating_sub(self.draft.saved_at)
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A stable file name for the draft belonging to a document path. There is a
/// single untitled draft slot; named files are keyed by their path string.
pub fn draft_id_for(path: Option<&Path>) -> String {
    match path {
        Some(path) => {
            let hash = hash_bytes(path.to_string_lossy().as_bytes());
            format!("draft-{hash:016x}.json")
        }
        None => "draft-untitled.json".to_owned(),
    }
}

#[derive(Clone, Debug)]
pub struct RecoveryStore {
    dir: PathBuf,
}

impl RecoveryStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for_id(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    /// Persist the current unsaved buffer for `path`. Timestamp is filled in
    /// by the caller. Uses an atomic private write and never touches the
    /// document directory.
    pub fn save(&self, path: Option<&Path>, draft: &RecoveryDraft) -> Result<String, String> {
        ensure_private_dir(&self.dir)?;
        let id = draft_id_for(path);
        let bytes = serde_json::to_vec(draft)
            .map_err(|err| format!("无法序列化恢复草稿：{err}"))?;
        atomic_write_private(&self.path_for_id(&id), &bytes)?;
        Ok(id)
    }

    pub fn list(&self) -> Vec<StoredDraft> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut drafts = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !(name.starts_with("draft-") && name.ends_with(".json")) {
                continue;
            }
            let id = name.to_owned();
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(draft) = serde_json::from_slice::<RecoveryDraft>(&bytes) else {
                continue;
            };
            if draft.version != 1 {
                continue;
            }
            drafts.push(StoredDraft {
                id,
                file: path,
                draft,
            });
        }
        drafts.sort_by(|a, b| {
            b.draft
                .saved_at
                .cmp(&a.draft.saved_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        drafts
    }

    pub fn remove(&self, stored: &StoredDraft) -> Result<(), String> {
        match fs::remove_file(&stored.file) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("无法删除恢复草稿：{err}")),
        }
    }

    /// Remove the draft for `path` (or the untitled slot), if present.
    pub fn discard_for(&self, path: Option<&Path>) -> Result<(), String> {
        let path = self.path_for_id(&draft_id_for(path));
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("无法删除恢复草稿：{err}")),
        }
    }

    pub fn discard_by_id(&self, id: &str) -> Result<(), String> {
        let path = self.path_for_id(id);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("无法删除恢复草稿：{err}")),
        }
    }

    /// Remove drafts older than `max_age_seconds`; returns how many were
    /// removed.
    pub fn cleanup_old(&self, max_age_seconds: u64) -> usize {
        let now = now_unix();
        let mut removed = 0;
        for stored in self.list() {
            if stored.age_seconds(now) > max_age_seconds {
                if self.remove(&stored).is_ok() {
                    removed += 1;
                }
            }
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn temp_paths(name: &str) -> AppPaths {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "tiemo-storage-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        AppPaths::at(dir)
    }

    #[test]
    fn settings_defaults_and_roundtrip() {
        let paths = temp_paths("settings");
        let loaded = Settings::load(&paths);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.warning.is_none());

        let settings = Settings {
            theme: ThemeChoice::Dark,
            editor_font_size: 18.0,
            preview_font_size: 20.0,
            remote_images: false,
        };
        settings.save(&paths).unwrap();
        let loaded = Settings::load(&paths);
        assert_eq!(loaded.settings, settings);
        let mode = fs::metadata(paths.settings_file()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode & 0o077, 0, "settings file must not be group/other readable");
        fs::remove_dir_all(&paths.data_dir).unwrap();
    }

    #[test]
    fn settings_are_clamped_and_corrupt_file_falls_back() {
        let paths = temp_paths("corrupt");
        fs::create_dir_all(&paths.data_dir).unwrap();
        fs::write(
            paths.settings_file(),
            br#"{"theme":"dark","editor_font_size":99,"preview_font_size":1,"remote_images":false}"#,
        )
        .unwrap();
        let loaded = Settings::load(&paths);
        assert_eq!(loaded.settings.editor_font_size, MAX_FONT_SIZE);
        assert_eq!(loaded.settings.preview_font_size, MIN_FONT_SIZE);
        assert_eq!(loaded.settings.theme, ThemeChoice::Dark);
        assert!(!loaded.settings.remote_images);

        fs::write(paths.settings_file(), b"not json").unwrap();
        let loaded = Settings::load(&paths);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.warning.is_some());
        fs::remove_dir_all(&paths.data_dir).unwrap();
    }

    fn sample_draft(content: &str, original_path: Option<&str>, saved_at: u64) -> RecoveryDraft {
        RecoveryDraft {
            version: 1,
            original_path: original_path.map(str::to_owned),
            saved_at,
            content: content.to_owned(),
            base_hash: Some(42),
            bom: false,
            eol: Eol::Lf,
            read_only: false,
        }
    }

    #[test]
    fn recovery_roundtrip_list_and_discard() {
        let paths = temp_paths("recovery");
        let store = RecoveryStore::new(paths.recovery_dir());
        let draft = sample_draft("hello 恢复", Some("/tmp/note.md"), now_unix());
        store.save(Some(Path::new("/tmp/note.md")), &draft).unwrap();
        let untitled = sample_draft("untitled", None, now_unix() + 1);
        store.save(None, &untitled).unwrap();

        let list = store.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].draft.content, "untitled");
        assert_eq!(list[1].draft.original_path.as_deref(), Some("/tmp/note.md"));
        assert_eq!(list[1].draft.content, "hello 恢复");

        store.discard_for(Some(Path::new("/tmp/note.md"))).unwrap();
        assert_eq!(store.list().len(), 1);
        store.discard_by_id(&list[0].id).unwrap();
        assert!(store.list().is_empty());
        fs::remove_dir_all(&paths.data_dir).unwrap();
    }

    #[test]
    fn recovery_ignores_corrupt_drafts_and_cleans_old() {
        let paths = temp_paths("cleanup");
        let store = RecoveryStore::new(paths.recovery_dir());
        fs::create_dir_all(&store.dir).unwrap();
        fs::write(store.dir.join("draft-corrupt.json"), b"garbage").unwrap();
        let old = sample_draft("old", None, now_unix().saturating_sub(DRAFT_MAX_AGE_SECONDS + 10));
        store.save(None, &old).unwrap();
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.cleanup_old(DRAFT_MAX_AGE_SECONDS), 1);
        assert!(store.list().is_empty());
        assert!(store.dir.join("draft-corrupt.json").exists());

        fs::write(store.dir.join("settings.json"), b"x").unwrap();
        fs::remove_dir_all(&paths.data_dir).unwrap();
    }
}
