// Copyright (C) 2026 ankvei
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.
use crate::error::AppError;
use crate::lang;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const CURRENT_SCHEMA_VERSION: u32 = 1;
const DEFAULT_WIDTH: u32 = 800;
const DEFAULT_HEIGHT: u32 = 450;
const DEFAULT_MEMORY_MB: u32 = 4096;

/// User-configurable launcher settings, independent of persistence details.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub minecraft_dir: PathBuf,
    pub selected_modpack: String,
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub use_launcher_language: bool,
    pub launcher_language: String,
    pub minecraft_arguments: String,
    pub java_path: Option<PathBuf>,
    pub memory_mb: u32,
    pub hide_launcher_during_game: bool,
    #[serde(default)]
    pub active_ely_account: Option<String>,
    #[serde(skip)]
    pub curseforge_api_key: Option<String>,
    #[serde(default)]
    pub(crate) curseforge_api_key_disabled: bool,
    #[serde(default)]
    pub curseforge_download_directory: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        let minecraft_dir = env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".minecraft");
        Self {
            minecraft_dir,
            selected_modpack: String::new(),
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            fullscreen: false,
            use_launcher_language: false,
            launcher_language: lang::detect_system_language().to_owned(),
            minecraft_arguments: String::new(),
            java_path: None,
            memory_mb: DEFAULT_MEMORY_MB,
            hide_launcher_during_game: true,
            active_ely_account: None,
            curseforge_api_key: None,
            curseforge_api_key_disabled: false,
            curseforge_download_directory: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SettingsLoad {
    pub settings: Settings,
    pub warnings: Vec<StorageWarning>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageWarning {
    CorruptConfigArchived {
        original_path: PathBuf,
        archived_path: PathBuf,
        detail: String,
    },
    SecretMigrationUnavailable {
        detail: String,
    },
}

impl StorageWarning {
    pub fn render(&self) -> String {
        match self {
            Self::CorruptConfigArchived {
                original_path,
                archived_path,
                detail,
            } => {
                let mut message = lang::t("storage.warning.config_recovered").to_owned();
                message = message.replace("{path}", &original_path.display().to_string());
                message = message.replace("{backup}", &archived_path.display().to_string());
                message.replace("{detail}", detail)
            }
            Self::SecretMigrationUnavailable { detail } => {
                let mut message = lang::t("storage.warning.secret_migration_failed").to_owned();
                message = message.replace("{detail}", detail);
                message
            }
        }
    }
}

#[derive(Serialize)]
struct SettingsDocument<'a> {
    schema_version: u32,
    settings: &'a Settings,
}

#[derive(Deserialize)]
struct SchemaVersionProbe {
    #[serde(default, alias = "schemaVersion")]
    schema_version: Option<u32>,
}

#[derive(Deserialize)]
struct VersionedSettingsDocument {
    schema_version: u32,
    settings: StoredSettings,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredSettings {
    #[serde(flatten)]
    settings: Settings,
    curseforge_api_key: Option<String>,
}

struct ParsedSettings {
    settings: Settings,
    legacy_curseforge_api_key: Option<String>,
}

#[derive(Debug)]
enum SettingsParseError {
    Json(serde_json::Error),
    UnsupportedVersion(u32),
}

pub fn settings_path() -> PathBuf {
    env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("prplauncher")
        .join("settings.json")
}

pub fn load() -> Result<SettingsLoad, AppError> {
    load_from(&settings_path())
}

pub fn load_from(path: &Path) -> Result<SettingsLoad, AppError> {
    load_from_with_secret_store(path, &super::accounts::KeyringSecretStore)
}

pub fn load_from_with_secret_store(
    path: &Path,
    secret_store: &impl super::accounts::SecretStore,
) -> Result<SettingsLoad, AppError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SettingsLoad {
                settings: Settings::default(),
                warnings: Vec::new(),
            });
        }
        Err(source) => {
            return Err(AppError::Io {
                operation: "read settings".to_owned(),
                path: path.to_owned(),
                source,
            });
        }
    };

    match parse_settings(&bytes) {
        Ok(parsed) => {
            let mut warnings = Vec::new();
            let mut settings = parsed.settings;
            if let Some(legacy_secret) = parsed.legacy_curseforge_api_key {
                match crate::ely::unprotect_account_secret(&legacy_secret) {
                    Ok(secret) => match secret_store.set_secret("curseforge-api-key", &secret) {
                        Ok(()) => {
                            settings.curseforge_api_key = Some(secret);
                            if let Err(error) = save_to(path, &settings) {
                                warnings.push(StorageWarning::SecretMigrationUnavailable {
                                    detail: error.to_string(),
                                });
                            }
                        }
                        Err(detail) => {
                            settings.curseforge_api_key = Some(secret);
                            warnings.push(StorageWarning::SecretMigrationUnavailable { detail });
                        }
                    },
                    Err(detail) => {
                        warnings.push(StorageWarning::SecretMigrationUnavailable { detail })
                    }
                }
            } else if !settings.curseforge_api_key_disabled {
                match secret_store.get_secret("curseforge-api-key") {
                    Ok(secret) => settings.curseforge_api_key = secret,
                    Err(detail) => {
                        warnings.push(StorageWarning::SecretMigrationUnavailable { detail });
                    }
                }
            }
            Ok(SettingsLoad { settings, warnings })
        }
        Err(SettingsParseError::UnsupportedVersion(version)) => Err(AppError::ConfigParse {
            path: path.to_owned(),
            detail: format!("unsupported settings schema version {version}"),
        }),
        Err(SettingsParseError::Json(error)) => {
            let archived_path = archive_corrupt_file(path)?;
            Ok(SettingsLoad {
                settings: Settings::default(),
                warnings: vec![StorageWarning::CorruptConfigArchived {
                    original_path: path.to_owned(),
                    archived_path,
                    detail: error.to_string(),
                }],
            })
        }
    }
}

fn parse_settings(bytes: &[u8]) -> Result<ParsedSettings, SettingsParseError> {
    let probe: SchemaVersionProbe =
        serde_json::from_slice(bytes).map_err(SettingsParseError::Json)?;
    match probe.schema_version {
        None => {
            let stored: StoredSettings =
                serde_json::from_slice(bytes).map_err(SettingsParseError::Json)?;
            Ok(ParsedSettings {
                settings: stored.settings,
                legacy_curseforge_api_key: stored.curseforge_api_key,
            })
        }
        Some(version) if version == CURRENT_SCHEMA_VERSION => {
            let document: VersionedSettingsDocument =
                serde_json::from_slice(bytes).map_err(SettingsParseError::Json)?;
            if document.schema_version != CURRENT_SCHEMA_VERSION {
                return Err(SettingsParseError::UnsupportedVersion(
                    document.schema_version,
                ));
            }
            Ok(ParsedSettings {
                settings: document.settings.settings,
                legacy_curseforge_api_key: document.settings.curseforge_api_key,
            })
        }
        Some(version) => Err(SettingsParseError::UnsupportedVersion(version)),
    }
}

pub(super) fn archive_corrupt_file(path: &Path) -> Result<PathBuf, AppError> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings.json".to_owned());
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let parent = path.parent().unwrap_or_else(|| Path::new("."));

    for suffix in 0..1000_u32 {
        let suffix = if suffix == 0 {
            String::new()
        } else {
            format!(".{suffix}")
        };
        let archived_path = parent.join(format!("{file_name}.corrupted.{timestamp}{suffix}"));
        if archived_path.exists() {
            continue;
        }
        return fs::rename(path, &archived_path)
            .map(|()| archived_path)
            .map_err(|source| AppError::Io {
                operation: "archive corrupted settings".to_owned(),
                path: path.to_owned(),
                source,
            });
    }

    Err(AppError::Io {
        operation: "allocate a unique corrupted-settings filename".to_owned(),
        path: path.to_owned(),
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate a unique archive name",
        ),
    })
}

pub fn save_with_secret_store(
    path: &Path,
    settings: &Settings,
    secret_store: &impl super::accounts::SecretStore,
) -> Result<(), AppError> {
    let mut stored = settings.clone();
    let previous_secret = if let Some(secret) = settings.curseforge_api_key.as_deref() {
        let previous = secret_store
            .get_secret("curseforge-api-key")
            .map_err(|message| AppError::Auth { message })?;
        secret_store
            .set_secret("curseforge-api-key", secret)
            .map_err(|message| AppError::Auth { message })?;
        stored.curseforge_api_key_disabled = false;
        previous
    } else {
        None
    };
    if let Err(error) = save_to(path, &stored) {
        if settings.curseforge_api_key.is_some() {
            let rollback = match previous_secret {
                Some(previous) => secret_store.set_secret("curseforge-api-key", &previous),
                None => secret_store.delete_secret("curseforge-api-key"),
            };
            if let Err(rollback_error) = rollback {
                return Err(AppError::Auth {
                    message: format!(
                        "settings save failed ({error}); restoring the prior CurseForge key also failed ({rollback_error})"
                    ),
                });
            }
        }
        return Err(error);
    }
    if settings.curseforge_api_key_disabled {
        // A persisted tombstone prevents use even if deletion is unavailable.
        let _ = secret_store.delete_secret("curseforge-api-key");
    }
    Ok(())
}

pub fn save_to(path: &Path, settings: &Settings) -> Result<(), AppError> {
    let parent = path.parent().ok_or_else(|| AppError::Io {
        operation: "resolve settings directory".to_owned(),
        path: path.to_owned(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "settings path has no parent directory",
        ),
    })?;
    fs::create_dir_all(parent).map_err(|source| AppError::Io {
        operation: "create settings directory".to_owned(),
        path: parent.to_owned(),
        source,
    })?;

    let document = SettingsDocument {
        schema_version: CURRENT_SCHEMA_VERSION,
        settings,
    };
    let bytes = serde_json::to_vec_pretty(&document).map_err(|error| AppError::ConfigParse {
        path: path.to_owned(),
        detail: format!("could not serialize settings: {error}"),
    })?;
    write_atomically(path, &bytes)
}

fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_else(|| std::borrow::Cow::Borrowed("settings.json"));
    let temporary_path = loop {
        let counter = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{file_name}.{}.{}.tmp",
            std::process::id(),
            counter
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                let write_result = write_temp_file(&mut file, &candidate, bytes);
                drop(file);
                if let Err(error) = write_result {
                    let _ = fs::remove_file(&candidate);
                    return Err(error);
                }
                break candidate;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(AppError::Io {
                    operation: "create temporary settings file".to_owned(),
                    path: candidate,
                    source,
                });
            }
        }
    };

    if path.exists() {
        let backup_path = temporary_path.with_extension("bak");
        if let Err(source) = fs::copy(path, &backup_path) {
            let _ = fs::remove_file(&temporary_path);
            return Err(AppError::Io {
                operation: "back up settings before replacement".to_owned(),
                path: path.to_owned(),
                source,
            });
        }
        if let Err(source) = fs::remove_file(path) {
            let _ = fs::remove_file(&temporary_path);
            let _ = fs::remove_file(&backup_path);
            return Err(AppError::Io {
                operation: "prepare settings replacement".to_owned(),
                path: path.to_owned(),
                source,
            });
        }
        if let Err(source) = fs::rename(&temporary_path, path) {
            let restore_result = fs::copy(&backup_path, path);
            if restore_result.is_ok() {
                let _ = fs::remove_file(&backup_path);
            }
            let _ = fs::remove_file(&temporary_path);
            return Err(AppError::Io {
                operation: if restore_result.is_ok() {
                    "replace settings"
                } else {
                    "replace settings; backup remains available"
                }
                .to_owned(),
                path: path.to_owned(),
                source,
            });
        }
        let _ = fs::remove_file(&backup_path);
        Ok(())
    } else {
        fs::rename(&temporary_path, path).map_err(|source| {
            let _ = fs::remove_file(&temporary_path);
            AppError::Io {
                operation: "finalize settings file".to_owned(),
                path: path.to_owned(),
                source,
            }
        })
    }
}

fn write_temp_file(file: &mut File, path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    file.write_all(bytes).map_err(|source| AppError::Io {
        operation: "write temporary settings file".to_owned(),
        path: path.to_owned(),
        source,
    })?;
    file.sync_all().map_err(|source| AppError::Io {
        operation: "flush temporary settings file".to_owned(),
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::super::accounts::SecretStore;
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemorySecretStore(Mutex<HashMap<String, String>>);

    impl super::super::accounts::SecretStore for MemorySecretStore {
        fn get_secret(&self, key: &str) -> Result<Option<String>, String> {
            let values = self
                .0
                .lock()
                .map_err(|_| "test secret store lock poisoned".to_owned())?;
            Ok(values.get(key).cloned())
        }

        fn set_secret(&self, key: &str, secret: &str) -> Result<(), String> {
            let mut values = self
                .0
                .lock()
                .map_err(|_| "test secret store lock poisoned".to_owned())?;
            values.insert(key.to_owned(), secret.to_owned());
            Ok(())
        }

        fn delete_secret(&self, key: &str) -> Result<(), String> {
            let mut values = self
                .0
                .lock()
                .map_err(|_| "test secret store lock poisoned".to_owned())?;
            values.remove(key);
            Ok(())
        }
    }

    struct FailingSecretStore;

    impl super::super::accounts::SecretStore for FailingSecretStore {
        fn get_secret(&self, _key: &str) -> Result<Option<String>, String> {
            Err("credential store unavailable".to_owned())
        }

        fn set_secret(&self, _key: &str, _secret: &str) -> Result<(), String> {
            Err("credential store unavailable".to_owned())
        }

        fn delete_secret(&self, _key: &str) -> Result<(), String> {
            Err("credential store unavailable".to_owned())
        }
    }

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_path(name: &str) -> PathBuf {
        let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "prplauncher-storage-{name}-{}-{counter}",
            std::process::id()
        ))
    }

    #[test]
    fn missing_settings_load_defaults_without_warning() {
        let path = test_path("missing").join("settings.json");
        let loaded = load_from(&path).expect("missing settings should load defaults");
        assert!(loaded.warnings.is_empty());
        assert!(loaded.settings.selected_modpack.is_empty());
    }

    #[test]
    fn legacy_settings_load_and_save_as_versioned_document() {
        let directory = test_path("migration");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let legacy = serde_json::json!({ "memory_mb": 6144, "unknown_field": true });
        fs::write(
            &path,
            serde_json::to_vec(&legacy).expect("legacy JSON should serialize"),
        )
        .expect("legacy settings should be written");

        let secret_store = MemorySecretStore::default();
        let loaded =
            load_from_with_secret_store(&path, &secret_store).expect("legacy settings should load");
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.settings.memory_mb, 6144);
        save_to(&path, &loaded.settings).expect("settings should be saved in current format");
        let saved: VersionedSettingsDocument =
            serde_json::from_slice(&fs::read(&path).expect("saved settings should be readable"))
                .expect("saved settings should be versioned");
        assert_eq!(saved.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(saved.settings.settings.memory_mb, 6144);

        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn legacy_curseforge_key_moves_to_secret_store_and_is_removed_from_json() {
        let directory = test_path("curseforge-secret-migration");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let contents = br#"{"memory_mb":6144,"curseforge_api_key":"legacy-key"}"#;
        fs::write(&path, contents).expect("legacy settings should be written");
        let secret_store = MemorySecretStore::default();

        let loaded = load_from_with_secret_store(&path, &secret_store)
            .expect("legacy settings should migrate");

        assert!(loaded.warnings.is_empty());
        assert_eq!(
            loaded.settings.curseforge_api_key.as_deref(),
            Some("legacy-key")
        );
        assert_eq!(
            secret_store
                .get_secret("curseforge-api-key")
                .expect("secret lookup should work")
                .as_deref(),
            Some("legacy-key")
        );
        let persisted = fs::read_to_string(&path).expect("migrated settings should be readable");
        assert!(persisted.contains("schema_version"));
        assert!(!persisted.contains("legacy-key"));

        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn secret_store_failure_preserves_legacy_settings_file() {
        let directory = test_path("curseforge-secret-failure");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let contents = br#"{"memory_mb":6144,"curseforge_api_key":"legacy-key"}"#;
        fs::write(&path, contents).expect("legacy settings should be written");

        let loaded = load_from_with_secret_store(&path, &FailingSecretStore)
            .expect("unavailable keyring should not block other settings");

        assert_eq!(
            loaded.settings.curseforge_api_key.as_deref(),
            Some("legacy-key")
        );
        assert!(matches!(
            loaded.warnings.as_slice(),
            [StorageWarning::SecretMigrationUnavailable { .. }]
        ));
        assert_eq!(
            fs::read(&path).expect("legacy source should remain intact"),
            contents
        );

        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn disabled_curseforge_key_does_not_require_keyring_access_on_load() {
        let directory = test_path("curseforge-secret-disabled");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let settings = Settings {
            curseforge_api_key_disabled: true,
            ..Settings::default()
        };
        let document = SettingsDocument {
            schema_version: CURRENT_SCHEMA_VERSION,
            settings: &settings,
        };
        fs::write(
            &path,
            serde_json::to_vec(&document).expect("settings should serialize"),
        )
        .expect("settings should be written");

        let loaded = load_from_with_secret_store(&path, &FailingSecretStore)
            .expect("disabled credential should not block settings load");

        assert!(loaded.settings.curseforge_api_key.is_none());
        assert!(loaded.warnings.is_empty());
        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn saving_settings_never_serializes_the_curseforge_key() {
        let directory = test_path("curseforge-secret-save");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let settings = Settings {
            curseforge_api_key: Some("do-not-write-this".to_owned()),
            ..Settings::default()
        };

        save_to(&path, &settings).expect("settings should save");

        let persisted = fs::read_to_string(&path).expect("settings should be readable");
        assert!(!persisted.contains("do-not-write-this"));

        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn ordinary_settings_save_preserves_keyring_secret() {
        let directory = test_path("curseforge-secret-preserved");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let secret_store = MemorySecretStore::default();
        secret_store
            .set_secret("curseforge-api-key", "existing-key")
            .expect("test key should be stored");

        save_with_secret_store(&path, &Settings::default(), &secret_store)
            .expect("unrelated settings should save");
        let loaded = load_from_with_secret_store(&path, &secret_store)
            .expect("settings and existing key should load");

        assert_eq!(
            loaded.settings.curseforge_api_key.as_deref(),
            Some("existing-key")
        );
        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn failed_settings_write_restores_previous_secret() {
        let directory = test_path("curseforge-secret-rollback");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let blocker = directory.join("not-a-directory");
        fs::write(&blocker, b"blocker").expect("blocker file should be written");
        let path = blocker.join("settings.json");
        let secret_store = MemorySecretStore::default();
        secret_store
            .set_secret("curseforge-api-key", "previous-key")
            .expect("previous key should be stored");
        let settings = Settings {
            curseforge_api_key: Some("replacement-key".to_owned()),
            ..Settings::default()
        };

        let error = save_with_secret_store(&path, &settings, &secret_store)
            .expect_err("settings save should fail beneath a regular file");

        assert!(matches!(error, AppError::Io { .. }));
        assert_eq!(
            secret_store
                .get_secret("curseforge-api-key")
                .expect("secret lookup should work")
                .as_deref(),
            Some("previous-key")
        );
        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn explicitly_disabled_key_is_not_restored_from_keyring() {
        let directory = test_path("curseforge-secret-disabled-save");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let secret_store = MemorySecretStore::default();
        secret_store
            .set_secret("curseforge-api-key", "old-key")
            .expect("test key should be stored");
        let settings = Settings {
            curseforge_api_key_disabled: true,
            ..Settings::default()
        };

        save_with_secret_store(&path, &settings, &secret_store)
            .expect("explicit key removal should save");
        let loaded = load_from_with_secret_store(&path, &secret_store)
            .expect("disabled key should not be loaded");

        assert!(loaded.settings.curseforge_api_key.is_none());
        assert!(loaded.warnings.is_empty());
        assert_eq!(
            secret_store
                .get_secret("curseforge-api-key")
                .expect("secret lookup should work"),
            None
        );
        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn corrupt_settings_are_archived_and_not_overwritten() {
        let directory = test_path("corrupt");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let corrupt_contents = b"{ invalid json";
        fs::write(&path, corrupt_contents).expect("corrupt settings should be written");

        let loaded = load_from(&path).expect("corrupt settings should recover to defaults");
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.settings.selected_modpack.is_empty());
        let StorageWarning::CorruptConfigArchived {
            archived_path,
            original_path,
            ..
        } = &loaded.warnings[0]
        else {
            panic!("expected a corrupt-config warning");
        };
        assert_eq!(original_path, &path);
        assert!(archived_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .contains(".corrupted."));
        assert!(!path.exists());
        assert_eq!(
            fs::read(archived_path).expect("archive should be intact"),
            corrupt_contents
        );

        fs::remove_dir_all(directory).expect("test directory should be removed");
    }

    #[test]
    fn unsupported_schema_is_reported_without_archiving() {
        let directory = test_path("future-schema");
        fs::create_dir_all(&directory).expect("test directory should be created");
        let path = directory.join("settings.json");
        let contents = br#"{"schema_version":99,"settings":{}}"#;
        fs::write(&path, contents).expect("future schema should be written");

        let error = load_from(&path).expect_err("future schema must not be overwritten");
        assert!(matches!(error, AppError::ConfigParse { .. }));
        assert_eq!(
            fs::read(&path).expect("source file should remain intact"),
            contents
        );

        fs::remove_dir_all(directory).expect("test directory should be removed");
    }
}
