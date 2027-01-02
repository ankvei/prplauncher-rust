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
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const CURRENT_SCHEMA_VERSION: u32 = 1;
const KEYRING_SERVICE: &str = "com.ankvei.prplauncher.ely";

/// Non-secret account data persisted in the launcher-owned account document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountMeta {
    pub id: String,
    pub username: String,
    pub login: String,
}

/// Account data hydrated with credentials from a `SecretStore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRecord {
    pub meta: AccountMeta,
    pub client_token: String,
    pub access_token: String,
}

/// Injectable boundary for secure credential storage.
pub trait SecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, String>;
    fn set_secret(&self, key: &str, secret: &str) -> Result<(), String>;
    fn delete_secret(&self, key: &str) -> Result<(), String>;
}

/// Operating-system credential-store implementation backed by the `keyring` crate.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyringSecretStore;

impl SecretStore for KeyringSecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, String> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key)
            .map_err(|error| format!("could not open system keyring entry: {error}"))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(format!("could not read system keyring entry: {error}")),
        }
    }

    fn set_secret(&self, key: &str, secret: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key)
            .map_err(|error| format!("could not open system keyring entry: {error}"))?;
        entry
            .set_password(secret)
            .map_err(|error| format!("could not write system keyring entry: {error}"))
    }

    fn delete_secret(&self, key: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key)
            .map_err(|error| format!("could not open system keyring entry: {error}"))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("could not remove system keyring entry: {error}")),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct AccountDocument {
    schema_version: u32,
    accounts: Vec<AccountMeta>,
}

#[derive(Deserialize)]
struct SchemaVersionProbe {
    #[serde(default, alias = "schemaVersion")]
    schema_version: Option<u32>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct LegacyAccountDocument {
    accounts: Vec<LegacyAccount>,
}

#[derive(Deserialize)]
struct LegacyAccount {
    id: String,
    username: String,
    #[serde(default)]
    login: String,
    client_token: String,
    access_token: String,
}

#[derive(Deserialize)]
struct CurrentAccountDocument {
    schema_version: u32,
    accounts: Vec<AccountMeta>,
}

pub fn load(path: &Path) -> Result<Vec<AccountRecord>, AppError> {
    load_with_store(path, &KeyringSecretStore)
}

pub fn load_with_store(
    path: &Path,
    secret_store: &impl SecretStore,
) -> Result<Vec<AccountRecord>, AppError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if !restore_account_backup(path)? {
                return Ok(Vec::new());
            }
            fs::read(path).map_err(|source| AppError::Io {
                operation: "read recovered account metadata".to_owned(),
                path: path.to_owned(),
                source,
            })?
        }
        Err(source) => {
            return Err(AppError::Io {
                operation: "read account metadata".to_owned(),
                path: path.to_owned(),
                source,
            });
        }
    };
    let probe: SchemaVersionProbe = match serde_json::from_slice(&bytes) {
        Ok(probe) => probe,
        Err(error) => return recover_or_archive(path, secret_store, error),
    };

    match probe.schema_version {
        None => migrate_legacy_accounts(path, &bytes, secret_store),
        Some(CURRENT_SCHEMA_VERSION) => {
            let document: CurrentAccountDocument = match serde_json::from_slice(&bytes) {
                Ok(document) => document,
                Err(error) => return recover_or_archive(path, secret_store, error),
            };
            if document.schema_version != CURRENT_SCHEMA_VERSION {
                return Err(AppError::ConfigParse {
                    path: path.to_owned(),
                    detail: format!(
                        "unsupported account data schema version {}",
                        document.schema_version
                    ),
                });
            }
            document
                .accounts
                .into_iter()
                .map(|meta| {
                    let client_token = secret_store
                        .get_secret(&secret_key(&meta.id, "client"))
                        .map_err(|message| AppError::Auth { message })?
                        .ok_or_else(|| AppError::Auth {
                            message: format!(
                                "missing client token in system keyring for {}",
                                meta.id
                            ),
                        })?;
                    let access_token = secret_store
                        .get_secret(&secret_key(&meta.id, "access"))
                        .map_err(|message| AppError::Auth { message })?
                        .ok_or_else(|| AppError::Auth {
                            message: format!(
                                "missing access token in system keyring for {}",
                                meta.id
                            ),
                        })?;
                    Ok(AccountRecord {
                        meta,
                        client_token,
                        access_token,
                    })
                })
                .collect()
        }
        Some(version) => Err(AppError::ConfigParse {
            path: path.to_owned(),
            detail: format!("unsupported account data schema version {version}"),
        }),
    }
}

fn migrate_legacy_accounts(
    path: &Path,
    bytes: &[u8],
    secret_store: &impl SecretStore,
) -> Result<Vec<AccountRecord>, AppError> {
    let document: LegacyAccountDocument = match serde_json::from_slice(bytes) {
        Ok(document) => document,
        Err(error) => return recover_or_archive(path, secret_store, error),
    };
    let records = document
        .accounts
        .into_iter()
        .map(|account| {
            Ok(AccountRecord {
                meta: AccountMeta {
                    id: account.id,
                    username: account.username,
                    login: account.login,
                },
                client_token: crate::ely::unprotect_account_secret(&account.client_token)
                    .map_err(|message| AppError::Auth { message })?,
                access_token: crate::ely::unprotect_account_secret(&account.access_token)
                    .map_err(|message| AppError::Auth { message })?,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    // Persist credentials first. If the keyring is unavailable, the original
    // account JSON is left untouched so no credentials are lost.
    save_with_store(path, &records, secret_store)?;
    Ok(records)
}

pub fn save(path: &Path, accounts: &[AccountRecord]) -> Result<(), AppError> {
    save_with_store(path, accounts, &KeyringSecretStore)
}

pub fn save_with_store(
    path: &Path,
    accounts: &[AccountRecord],
    secret_store: &impl SecretStore,
) -> Result<(), AppError> {
    save_with_store_and_writer(path, accounts, secret_store, |path, bytes| {
        crate::ely::replace_file_atomically(path, bytes).map_err(|source| AppError::Io {
            operation: "replace account metadata".to_owned(),
            path: path.to_owned(),
            source,
        })
    })
}

fn save_with_store_and_writer(
    path: &Path,
    accounts: &[AccountRecord],
    secret_store: &impl SecretStore,
    write_metadata: impl FnOnce(&Path, &[u8]) -> Result<(), AppError>,
) -> Result<(), AppError> {
    let previous_ids = existing_account_ids(path)?;
    let updates = accounts
        .iter()
        .flat_map(|account| {
            [
                (
                    secret_key(&account.meta.id, "client"),
                    account.client_token.clone(),
                ),
                (
                    secret_key(&account.meta.id, "access"),
                    account.access_token.clone(),
                ),
            ]
        })
        .collect::<Vec<_>>();
    let previous_secrets = updates
        .iter()
        .map(|(key, _)| {
            secret_store
                .get_secret(key)
                .map(|previous| (key.clone(), previous))
                .map_err(|message| AppError::Auth { message })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let document = AccountDocument {
        schema_version: CURRENT_SCHEMA_VERSION,
        accounts: accounts
            .iter()
            .map(|account| account.meta.clone())
            .collect(),
    };
    let bytes = serde_json::to_vec_pretty(&document).map_err(|error| AppError::ConfigParse {
        path: path.to_owned(),
        detail: format!("could not serialize account metadata: {error}"),
    })?;
    for (index, (key, secret)) in updates.iter().enumerate() {
        if let Err(error) = secret_store.set_secret(key, secret) {
            let rollback_error = restore_secrets(&previous_secrets[..=index], secret_store).err();
            return Err(AppError::Auth {
                message: match rollback_error {
                    Some(rollback_error) => format!(
                        "could not store account credentials: {error}; restoring previous credentials also failed: {rollback_error}"
                    ),
                    None => format!("could not store account credentials: {error}"),
                },
            });
        }
    }
    if let Err(error) = write_metadata(path, &bytes) {
        let rollback_error = restore_secrets(&previous_secrets, secret_store).err();
        return Err(match rollback_error {
            Some(rollback_error) => AppError::Auth {
                message: format!(
                    "{error}; restoring previous credentials also failed: {rollback_error}"
                ),
            },
            None => error,
        });
    }

    let active_ids = accounts
        .iter()
        .map(|account| account.meta.id.as_str())
        .collect::<HashSet<_>>();
    for removed_id in previous_ids
        .into_iter()
        .filter(|id| !active_ids.contains(id.as_str()))
    {
        secret_store
            .delete_secret(&secret_key(&removed_id, "client"))
            .map_err(|message| AppError::Auth { message })?;
        secret_store
            .delete_secret(&secret_key(&removed_id, "access"))
            .map_err(|message| AppError::Auth { message })?;
    }
    Ok(())
}

fn restore_secrets(
    previous: &[(String, Option<String>)],
    secret_store: &impl SecretStore,
) -> Result<(), String> {
    let mut errors = Vec::new();
    for (key, secret) in previous.iter().rev() {
        let result = match secret {
            Some(secret) => secret_store.set_secret(key, secret),
            None => secret_store.delete_secret(key),
        };
        if let Err(error) = result {
            errors.push(error);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn existing_account_ids(path: &Path) -> Result<Vec<String>, AppError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(AppError::Io {
                operation: "inspect existing account metadata".to_owned(),
                path: path.to_owned(),
                source,
            });
        }
    };
    let probe: SchemaVersionProbe =
        serde_json::from_slice(&bytes).map_err(|error| archive_parse_error(path, error))?;
    match probe.schema_version {
        None => {
            let _: LegacyAccountDocument =
                serde_json::from_slice(&bytes).map_err(|error| archive_parse_error(path, error))?;
            Ok(Vec::new())
        }
        Some(CURRENT_SCHEMA_VERSION) => {
            let document: CurrentAccountDocument =
                serde_json::from_slice(&bytes).map_err(|error| archive_parse_error(path, error))?;
            if document.schema_version != CURRENT_SCHEMA_VERSION {
                return Err(AppError::ConfigParse {
                    path: path.to_owned(),
                    detail: format!(
                        "unsupported account data schema version {}",
                        document.schema_version
                    ),
                });
            }
            Ok(document
                .accounts
                .into_iter()
                .map(|account| account.id)
                .collect())
        }
        Some(version) => Err(AppError::ConfigParse {
            path: path.to_owned(),
            detail: format!("unsupported account data schema version {version}"),
        }),
    }
}

fn recover_or_archive(
    path: &Path,
    secret_store: &impl SecretStore,
    error: serde_json::Error,
) -> Result<Vec<AccountRecord>, AppError> {
    if restore_account_backup(path)? {
        return load_with_store(path, secret_store);
    }
    Err(archive_parse_error(path, error))
}

/// Restores a valid backup left behind if the process stopped while replacing
/// the account document. The damaged document is archived before restoration.
fn restore_account_backup(path: &Path) -> Result<bool, AppError> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "ely_accounts.json".to_owned());
    let prefix = format!(".{file_name}.prplauncher.");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let Ok(entries) = fs::read_dir(parent) else {
        return Ok(false);
    };
    let mut candidates = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with(&prefix) || !name.ends_with(".bak") {
                return None;
            }
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            Some((modified, entry.path()))
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));

    let backup = candidates.into_iter().find_map(|(_, candidate)| {
        let bytes = fs::read(&candidate).ok()?;
        is_supported_account_document(&bytes).then_some((candidate, bytes))
    });
    let Some((_backup_path, bytes)) = backup else {
        return Ok(false);
    };

    if path.exists() {
        super::settings::archive_corrupt_file(path)?;
    }
    crate::ely::replace_file_atomically(path, &bytes).map_err(|source| AppError::Io {
        operation: "restore account metadata backup".to_owned(),
        path: path.to_owned(),
        source,
    })?;
    Ok(true)
}

fn is_supported_account_document(bytes: &[u8]) -> bool {
    let Ok(probe) = serde_json::from_slice::<SchemaVersionProbe>(bytes) else {
        return false;
    };
    match probe.schema_version {
        None => serde_json::from_slice::<LegacyAccountDocument>(bytes).is_ok(),
        Some(CURRENT_SCHEMA_VERSION) => serde_json::from_slice::<CurrentAccountDocument>(bytes)
            .is_ok_and(|document| document.schema_version == CURRENT_SCHEMA_VERSION),
        Some(_) => false,
    }
}

fn archive_parse_error(path: &Path, error: serde_json::Error) -> AppError {
    let detail = error.to_string();
    let detail = match super::settings::archive_corrupt_file(path) {
        Ok(archived_path) => format!(
            "invalid account metadata was preserved at {}: {detail}",
            archived_path.display()
        ),
        Err(archive_error) => {
            format!("invalid account metadata could not be archived: {archive_error}; {detail}")
        }
    };
    AppError::ConfigParse {
        path: path.to_owned(),
        detail,
    }
}

fn secret_key(account_id: &str, kind: &str) -> String {
    format!("account/{account_id}/{kind}")
}

/// In-memory backend used by unit tests and available for isolated environments.
#[cfg(test)]
#[derive(Default)]
struct MemorySecretStore(std::sync::Mutex<HashMap<String, String>>);

#[cfg(test)]
impl SecretStore for MemorySecretStore {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_path(name: &str) -> PathBuf {
        let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "prplauncher-storage-accounts-{name}-{}-{counter}.json",
            std::process::id()
        ))
    }

    fn sample_account() -> AccountRecord {
        AccountRecord {
            meta: AccountMeta {
                id: "0123456789abcdef0123456789abcdef".to_owned(),
                username: "Player".to_owned(),
                login: "player@example.com".to_owned(),
            },
            client_token: "client-secret".to_owned(),
            access_token: "access-secret".to_owned(),
        }
    }

    #[test]
    fn account_metadata_contains_no_tokens_and_round_trips_through_secret_store() {
        let path = test_path("round-trip");
        let store = MemorySecretStore::default();
        let accounts = vec![sample_account()];

        save_with_store(&path, &accounts, &store).expect("account metadata should save");
        let bytes = fs::read(&path).expect("account metadata should be readable");
        let json = String::from_utf8(bytes).expect("account metadata should be UTF-8");
        assert!(!json.contains("client-secret"));
        assert!(!json.contains("access-secret"));
        assert!(json.contains("schema_version"));
        assert_eq!(
            load_with_store(&path, &store).expect("account should load"),
            accounts
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn legacy_plaintext_accounts_migrate_only_after_secrets_are_stored() {
        let path = test_path("legacy");
        let store = MemorySecretStore::default();
        fs::write(
            &path,
            br#"{"accounts":[{"id":"account-id","username":"Player","client_token":"old-client","access_token":"old-access"}]}"#,
        )
        .expect("legacy data should be written");

        let accounts = load_with_store(&path, &store).expect("legacy account should migrate");
        assert_eq!(accounts[0].client_token, "old-client");
        assert_eq!(accounts[0].access_token, "old-access");
        let stored = fs::read_to_string(&path).expect("migrated metadata should be readable");
        assert!(!stored.contains("old-client"));
        assert!(!stored.contains("old-access"));
        assert!(stored.contains("schema_version"));

        let _ = fs::remove_file(path);
    }

    #[test]
    fn missing_account_metadata_loads_as_an_empty_list() {
        let path = test_path("missing");
        let store = MemorySecretStore::default();
        assert!(load_with_store(&path, &store)
            .expect("missing account file should be empty")
            .is_empty());
    }

    struct FailSecondSetStore {
        inner: MemorySecretStore,
        set_count: std::sync::atomic::AtomicUsize,
    }

    impl SecretStore for FailSecondSetStore {
        fn get_secret(&self, key: &str) -> Result<Option<String>, String> {
            self.inner.get_secret(key)
        }

        fn set_secret(&self, key: &str, secret: &str) -> Result<(), String> {
            let set_count = self
                .set_count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if set_count == 1 {
                return Err("injected keyring write failure".to_owned());
            }
            self.inner.set_secret(key, secret)
        }

        fn delete_secret(&self, key: &str) -> Result<(), String> {
            self.inner.delete_secret(key)
        }
    }

    struct FailingSecretStore;

    impl SecretStore for FailingSecretStore {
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

    #[test]
    fn partial_keyring_write_is_rolled_back_when_a_later_secret_fails() {
        let path = test_path("partial-keyring-write");
        let store = FailSecondSetStore {
            inner: MemorySecretStore::default(),
            set_count: std::sync::atomic::AtomicUsize::new(0),
        };

        let error = save_with_store(&path, &[sample_account()], &store)
            .expect_err("injected second secret write should fail");

        assert!(error.to_string().contains("injected keyring write failure"));
        assert_eq!(
            store
                .inner
                .get_secret(&secret_key("0123456789abcdef0123456789abcdef", "client"))
                .expect("secret lookup should work"),
            None
        );
        assert_eq!(
            store
                .inner
                .get_secret(&secret_key("0123456789abcdef0123456789abcdef", "access"))
                .expect("secret lookup should work"),
            None
        );
    }

    #[test]
    fn metadata_replace_failure_restores_previous_account_tokens() {
        let path = test_path("metadata-replace-failure");
        let account = sample_account();
        let initial_document = AccountDocument {
            schema_version: CURRENT_SCHEMA_VERSION,
            accounts: vec![account.meta.clone()],
        };
        let initial_bytes = serde_json::to_vec(&initial_document)
            .expect("initial account metadata should serialize");
        fs::write(&path, &initial_bytes).expect("initial account metadata should be written");
        let store = MemorySecretStore::default();
        store
            .set_secret(&secret_key(&account.meta.id, "client"), "previous-client")
            .expect("previous client token should be stored");
        store
            .set_secret(&secret_key(&account.meta.id, "access"), "previous-access")
            .expect("previous access token should be stored");

        let error =
            save_with_store_and_writer(&path, std::slice::from_ref(&account), &store, |path, _| {
                Err(AppError::Io {
                    operation: "injected metadata replacement failure".to_owned(),
                    path: path.to_owned(),
                    source: std::io::Error::other("injected failure"),
                })
            })
            .expect_err("injected metadata replacement should fail");

        assert!(error
            .to_string()
            .contains("injected metadata replacement failure"));
        assert_eq!(
            store
                .get_secret(&secret_key(&account.meta.id, "client"))
                .expect("client token lookup should work")
                .as_deref(),
            Some("previous-client")
        );
        assert_eq!(
            store
                .get_secret(&secret_key(&account.meta.id, "access"))
                .expect("access token lookup should work")
                .as_deref(),
            Some("previous-access")
        );
        assert_eq!(
            fs::read(&path).expect("metadata should remain intact"),
            initial_bytes
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn failed_legacy_migration_keeps_original_tokens_readable() {
        let path = test_path("migration-failure");
        let contents = br#"{"accounts":[{"id":"account-id","username":"Player","client_token":"legacy-client","access_token":"legacy-access"}]}"#;
        fs::write(&path, contents).expect("legacy account file should be written");

        let error = load_with_store(&path, &FailingSecretStore)
            .expect_err("failed keyring migration should be reported");

        assert!(error.to_string().contains("credential store unavailable"));
        assert_eq!(
            fs::read(&path).expect("legacy source should remain"),
            contents
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn interrupted_account_replace_recovers_from_a_valid_backup() {
        let path = test_path("recover-backup");
        let store = MemorySecretStore::default();
        let account = sample_account();
        save_with_store(&path, std::slice::from_ref(&account), &store)
            .expect("account metadata should save");
        let valid_metadata = fs::read(&path).expect("account metadata should be readable");
        let file_name = path.file_name().unwrap().to_string_lossy();
        let backup = path.with_file_name(format!(".{file_name}.prplauncher.1.1.bak"));
        fs::write(&backup, valid_metadata).expect("backup should be written");
        fs::write(&path, b"{ interrupted write")
            .expect("damaged account metadata should be written");

        let recovered = load_with_store(&path, &store).expect("backup should be restored");

        assert_eq!(recovered, vec![account]);
        assert!(serde_json::from_slice::<CurrentAccountDocument>(
            &fs::read(&path).expect("recovered metadata should be readable")
        )
        .is_ok());
        let archived = fs::read_dir(path.parent().unwrap())
            .expect("archive directory should be readable")
            .flatten()
            .map(|entry| entry.path())
            .find(|candidate| {
                candidate
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().contains(".corrupted."))
            })
            .expect("damaged metadata should be archived");
        assert_eq!(
            fs::read(&archived).expect("archived metadata should be readable"),
            b"{ interrupted write"
        );

        let _ = fs::remove_file(path);
        let _ = fs::remove_file(backup);
        let _ = fs::remove_file(archived);
    }

    #[test]
    fn corrupt_account_metadata_is_archived_and_reported() {
        let path = test_path("corrupt");
        let store = MemorySecretStore::default();
        let contents = b"{ invalid json";
        fs::write(&path, contents).expect("corrupt account metadata should be written");

        let error =
            load_with_store(&path, &store).expect_err("corrupt account metadata must be reported");
        assert!(error.to_string().contains("preserved at"));
        assert!(!path.exists());
        let parent = path.parent().expect("test path has a parent");
        let archived = fs::read_dir(parent)
            .expect("archive directory should be readable")
            .flatten()
            .map(|entry| entry.path())
            .find(|candidate| {
                candidate
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().contains(".corrupted."))
            })
            .expect("corrupt file should be archived");
        assert_eq!(
            fs::read(&archived).expect("archive should be readable"),
            contents
        );

        let _ = fs::remove_file(archived);
    }
}
