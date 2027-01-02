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
use crate::lang::{t, tf};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::hash_map::RandomState;
use std::env;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const AUTH_SERVER: &str = "https://authserver.ely.by";
pub const SKIN_SYSTEM: &str = "https://skinsystem.ely.by";
pub const SKIN_PAGE_URL: &str = "https://ely.by/skins";
pub const AUTH_LIB_VERSION: &str = "1.2.8";

const AUTH_LIB_URLS: [&str; 2] = [
    "https://authlib-injector.yushi.moe/artifact/56/authlib-injector-1.2.8.jar",
    "https://github.com/yushijinhun/authlib-injector/releases/download/v1.2.8/authlib-injector-1.2.8.jar",
];
const AUTH_LIB_SHA256: &str = "9c7f4343e6c82034958ffb48c14a2cb0c85928be7283103ce17da00c6d5a7b10";
const MAX_SKIN_REDIRECTS: usize = 4;
const MAX_AUTH_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_INJECTOR_BYTES: usize = 4 * 1024 * 1024;
const MAX_SKIN_BYTES: usize = 1024 * 1024;

pub const SKIN_PREVIEW_WIDTH: usize = 16;
pub const SKIN_PREVIEW_HEIGHT: usize = 32;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(0);
static OFFLINE_SKIN_SERVICE: OnceLock<OfflineSkinService> = OnceLock::new();

#[derive(Clone)]
struct OfflineSkinProfile {
    id: String,
    username: String,
    skin_png: Arc<Vec<u8>>,
    texture_hash: String,
    model: &'static str,
}

struct OfflineSkinService {
    base_url: String,
    profile: Arc<Mutex<OfflineSkinProfile>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElyAccount {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub login: String,
    pub client_token: String,
    pub access_token: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElyLoginResult {
    Success(ElyAccount),
    TwoFactorRequired,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionResponse {
    access_token: String,
    client_token: Option<String>,
    selected_profile: Option<Profile>,
    #[allow(dead_code)]
    available_profiles: Option<Vec<Profile>>,
}

#[derive(Clone, Debug, Deserialize)]
struct Profile {
    id: String,
    name: String,
}

fn user_agent() -> &'static str {
    concat!("prplauncher/", env!("CARGO_PKG_VERSION"), " (ely.by)")
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .https_only(true)
            .http_status_as_error(false)
            .build();
        config.into()
    })
}

pub fn launcher_data_dir() -> PathBuf {
    env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("prplauncher")
}

fn accounts_path_in(directory: &Path) -> PathBuf {
    directory.join("ely_accounts.json")
}

pub fn injector_path() -> PathBuf {
    launcher_data_dir()
        .join("authlib-injector")
        .join(AUTH_LIB_VERSION)
        .join("authlib-injector.jar")
}

fn skins_cache_dir() -> PathBuf {
    launcher_data_dir().join("skins")
}

fn skin_cache_path(account_id: &str) -> PathBuf {
    skins_cache_dir().join(format!("{}.png", sha1_hex(account_id)))
}

pub fn generate_client_token() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut random_state = RandomState::new().build_hasher();
    random_state.write_u128(now);
    random_state.write_u64(counter);
    random_state.write_u32(std::process::id());
    let mixed = random_state.finish();
    let mut hasher = Sha1::new();
    hasher.update(now.to_le_bytes());
    hasher.update(counter.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(mixed.to_le_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn load_accounts() -> Result<Vec<ElyAccount>, String> {
    crate::storage::accounts::load(&accounts_path_in(&launcher_data_dir()))
        .map(accounts_from_storage)
        .map_err(|error| error.user_message().render())
}

#[cfg(test)]
fn load_accounts_from(
    path: &Path,
    secret_store: &impl crate::storage::accounts::SecretStore,
) -> Result<Vec<ElyAccount>, String> {
    crate::storage::accounts::load_with_store(path, secret_store)
        .map(accounts_from_storage)
        .map_err(|error| error.user_message().render())
}

fn accounts_from_storage(
    accounts: Vec<crate::storage::accounts::AccountRecord>,
) -> Vec<ElyAccount> {
    accounts
        .into_iter()
        .map(|account| ElyAccount {
            id: account.meta.id,
            username: account.meta.username,
            login: account.meta.login,
            client_token: account.client_token,
            access_token: account.access_token,
        })
        .collect()
}

pub fn save_accounts(accounts: &[ElyAccount]) -> Result<(), String> {
    let records = accounts_to_storage(accounts);
    crate::storage::accounts::save(&accounts_path_in(&launcher_data_dir()), &records)
        .map_err(|error| error.user_message().render())
}

#[cfg(test)]
fn save_accounts_to(
    path: &Path,
    accounts: &[ElyAccount],
    secret_store: &impl crate::storage::accounts::SecretStore,
) -> Result<(), String> {
    let records = accounts_to_storage(accounts);
    crate::storage::accounts::save_with_store(path, &records, secret_store)
        .map_err(|error| error.user_message().render())
}

fn accounts_to_storage(accounts: &[ElyAccount]) -> Vec<crate::storage::accounts::AccountRecord> {
    accounts
        .iter()
        .map(|account| crate::storage::accounts::AccountRecord {
            meta: crate::storage::accounts::AccountMeta {
                id: account.id.clone(),
                username: account.username.clone(),
                login: account.login.clone(),
            },
            client_token: account.client_token.clone(),
            access_token: account.access_token.clone(),
        })
        .collect()
}

const PROTECTED_SECRET_PREFIX: &str = "dpapi:v1:";

pub(crate) fn unprotect_account_secret(secret: &str) -> Result<String, String> {
    let Some(encoded) = secret.strip_prefix(PROTECTED_SECRET_PREFIX) else {
        // Older account files may contain plaintext tokens. The storage layer
        // immediately migrates these values into the system keyring before it
        // replaces the legacy file.
        return Ok(secret.to_owned());
    };
    let encrypted = decode_hex(encoded).ok_or_else(|| t("ely.error.token_unprotect").to_owned())?;
    #[cfg(windows)]
    {
        let decrypted = dpapi_unprotect(&encrypted)
            .map_err(|error| tf!("ely.error.token_unprotect_detail", error = error))?;
        String::from_utf8(decrypted)
            .map_err(|error| tf!("ely.error.token_unprotect_detail", error = error))
    }
    #[cfg(not(windows))]
    {
        let _ = encrypted;
        Err(t("ely.error.token_unprotect").to_owned())
    }
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(digits, 16).ok()
        })
        .collect()
}

#[cfg(windows)]
fn dpapi_unprotect(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        size: u32,
        data: *mut u8,
    }

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptUnprotectData(
            input: *const DataBlob,
            description: *mut *mut u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            output: *mut DataBlob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    let size = u32::try_from(bytes.len())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let input = DataBlob {
        size,
        data: bytes.as_ptr() as *mut u8,
    };
    let mut output = DataBlob {
        size: 0,
        data: ptr::null_mut(),
    };
    let mut description = ptr::null_mut();
    // CRYPTPROTECT_UI_FORBIDDEN prevents Windows from showing unexpected dialogs.
    let succeeded = unsafe {
        CryptUnprotectData(
            &input,
            &mut description,
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
            0x1,
            &mut output,
        )
    };
    if !description.is_null() {
        // SAFETY: DPAPI allocated this description and LocalFree releases it.
        unsafe {
            LocalFree(description.cast());
        }
    }
    if succeeded == 0 {
        if !output.data.is_null() {
            // SAFETY: DPAPI allocated this output buffer even though the call failed.
            unsafe {
                LocalFree(output.data.cast());
            }
        }
        return Err(std::io::Error::last_os_error());
    }
    if output.size > 0 && output.data.is_null() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "DPAPI returned an empty output pointer",
        ));
    }
    let result = if output.size == 0 {
        Vec::new()
    } else {
        // SAFETY: DPAPI returned a readable buffer of `output.size` bytes.
        unsafe { std::slice::from_raw_parts(output.data, output.size as usize).to_vec() }
    };
    if !output.data.is_null() {
        // SAFETY: DPAPI allocated this output buffer and LocalFree releases it.
        unsafe {
            LocalFree(output.data.cast());
        }
    }
    Ok(result)
}

pub fn find_account<'a>(accounts: &'a [ElyAccount], id: &str) -> Option<&'a ElyAccount> {
    accounts.iter().find(|account| account.id == id)
}

pub fn authenticate(
    login: &str,
    password: &str,
    totp: Option<&str>,
    client_token: &str,
) -> Result<ElyLoginResult, String> {
    let login = login.trim();
    if login.is_empty() || password.is_empty() {
        return Err(t("ely.error.credentials_required").to_owned());
    }
    let totp = totp.map(str::trim).filter(|code| !code.is_empty());
    let used_totp = totp.is_some();
    let password_field = match totp {
        Some(code) => format!("{password}:{code}"),
        None => password.to_owned(),
    };
    let payload = json!({
        "username": login,
        "password": password_field,
        "clientToken": client_token,
        "requestUser": false,
    });
    let (status, body) = post_json("/auth/authenticate", &payload)?;
    interpret_auth_response(status, &body, login, client_token, used_totp)
}

fn interpret_auth_response(
    status: u16,
    body: &str,
    login: &str,
    client_token: &str,
    used_totp: bool,
) -> Result<ElyLoginResult, String> {
    let message = server_message(body, status);
    if !used_totp && message.to_ascii_lowercase().contains("two factor") {
        return Ok(ElyLoginResult::TwoFactorRequired);
    }
    if !(200..300).contains(&status) {
        if status == 401 || status == 403 {
            return if used_totp {
                Err(tf!("ely.error.invalid_code", message = message))
            } else {
                Err(tf!("ely.error.invalid_credentials", message = message))
            };
        }
        return Err(tf!("ely.error.server", message = message));
    }
    let session: SessionResponse = serde_json::from_str(body)
        .map_err(|error| tf!("ely.error.invalid_response", error = error))?;
    Ok(ElyLoginResult::Success(account_from_session(
        session,
        login,
        client_token,
        None,
    )?))
}

fn account_from_session(
    session: SessionResponse,
    login: &str,
    fallback_client_token: &str,
    fallback_profile: Option<(&str, &str)>,
) -> Result<ElyAccount, String> {
    let profile = match session.selected_profile {
        Some(profile) => profile,
        None => match fallback_profile {
            Some((id, name)) => Profile {
                id: id.to_owned(),
                name: name.to_owned(),
            },
            None => return Err(t("ely.error.no_profile").to_owned()),
        },
    };
    let id = profile.id.trim().to_ascii_lowercase();
    let username = profile.name.trim().to_owned();
    let access_token = session.access_token.trim().to_owned();
    if id.is_empty() || username.is_empty() || access_token.is_empty() {
        return Err(t("ely.error.invalid_response_generic").to_owned());
    }
    let client_token = session
        .client_token
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback_client_token.to_owned());
    Ok(ElyAccount {
        id,
        username,
        login: login.trim().to_owned(),
        client_token,
        access_token,
    })
}

pub fn refresh_account(account: &ElyAccount) -> Result<ElyAccount, String> {
    let payload = json!({
        "accessToken": account.access_token,
        "clientToken": account.client_token,
        "requestUser": false,
    });
    let (status, body) = post_json("/auth/refresh", &payload)?;
    if !(200..300).contains(&status) {
        if status == 401 || status == 403 {
            return Err(t("ely.error.session_expired").to_owned());
        }
        return Err(tf!(
            "ely.error.server",
            message = server_message(&body, status)
        ));
    }
    let session: SessionResponse = serde_json::from_str(&body)
        .map_err(|error| tf!("ely.error.invalid_response", error = error))?;
    account_from_session(
        session,
        &account.login,
        &account.client_token,
        Some((&account.id, &account.username)),
    )
}

pub fn invalidate_account(account: &ElyAccount) -> Result<(), String> {
    let payload = json!({
        "accessToken": account.access_token,
        "clientToken": account.client_token,
    });
    let (status, body) = post_json("/auth/invalidate", &payload)?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(tf!(
            "ely.error.server",
            message = server_message(&body, status)
        ))
    }
}

fn post_json(path: &str, payload: &Value) -> Result<(u16, String), String> {
    let url = format!("{AUTH_SERVER}{path}");
    let body = serde_json::to_string(payload)
        .map_err(|error| tf!("ely.error.request_encode", error = error))?;
    let mut response = agent()
        .post(&url)
        .header("User-Agent", user_agent())
        .header("Content-Type", "application/json")
        .send(body)
        .map_err(|error| tf!("ely.error.network", error = error))?;
    let status = response.status().as_u16();
    let bytes = read_limited(
        response.body_mut().as_reader(),
        MAX_AUTH_RESPONSE_BYTES,
        || t("ely.error.response_too_large").to_owned(),
    )?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok((status, text))
}

fn read_limited(
    reader: impl Read,
    limit: usize,
    too_large: impl FnOnce() -> String,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| tf!("ely.error.read_response", error = error))?;
    if bytes.len() > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

fn server_message(body: &str, status: u16) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("errorMessage")
                .or_else(|| value.get("error"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|message| !message.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| format!("HTTP {status}"))
}

pub fn ensure_authlib_injector() -> Result<PathBuf, String> {
    let path = injector_path();
    if file_matches_sha256(&path, AUTH_LIB_SHA256) {
        return Ok(path);
    }
    let mut last_error = None;
    for url in AUTH_LIB_URLS {
        match download_bytes(url, MAX_INJECTOR_BYTES) {
            Ok(bytes) => {
                let actual = sha256_hex(&bytes);
                if actual != AUTH_LIB_SHA256 {
                    last_error = Some(tf!(
                        "ely.error.injector_checksum",
                        expected = AUTH_LIB_SHA256,
                        actual = actual
                    ));
                    continue;
                }
                replace_file_atomically(&path, &bytes)
                    .map_err(|error| tf!("ely.error.injector_save", error = error))?;
                return Ok(path);
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(tf!(
        "ely.error.injector_download",
        error = last_error.unwrap_or_else(|| t("common.unknown").to_owned())
    ))
}

fn file_matches_sha256(path: &Path, expected: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    bytes.len() <= MAX_INJECTOR_BYTES && sha256_hex(&bytes) == expected
}

fn download_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut response = agent()
        .get(url)
        .header("User-Agent", user_agent())
        .call()
        .map_err(|error| tf!("ely.error.network", error = error))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(tf!("ely.error.http_status", url = url, status = status));
    }
    read_limited(response.body_mut().as_reader(), max_bytes, || {
        tf!("ely.error.file_too_large", url = url)
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sha1_hex(value: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(value.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn fetch_skin_bytes(nickname: &str) -> Result<Option<Vec<u8>>, String> {
    let mut url = format!(
        "{SKIN_SYSTEM}/skins/{}.png",
        encode_path_segment(nickname.trim())
    );
    for _ in 0..MAX_SKIN_REDIRECTS {
        let mut response = agent()
            .get(&url)
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .header("User-Agent", user_agent())
            .call()
            .map_err(|error| tf!("ely.error.network", error = error))?;
        let status = response.status().as_u16();
        match status {
            200 => {
                let bytes = read_limited(response.body_mut().as_reader(), MAX_SKIN_BYTES, || {
                    t("ely.error.skin_too_large").to_owned()
                })?;
                return Ok(Some(bytes));
            }
            204 | 404 => return Ok(None),
            301 | 302 | 303 | 307 | 308 => {
                let location = response
                    .headers()
                    .get("location")
                    .and_then(|value| value.to_str().ok())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| tf!("ely.error.redirect_missing", url = url))?;
                url = normalize_skin_redirect(&url, location)?;
            }
            _ => return Err(tf!("ely.error.http_status", url = url, status = status)),
        }
    }
    Err(tf!("ely.error.too_many_redirects", url = url))
}

fn normalize_skin_redirect(current: &str, location: &str) -> Result<String, String> {
    let candidate = if let Some(rest) = location.strip_prefix("//") {
        format!("https://{rest}")
    } else if location.starts_with('/') {
        let origin = current
            .split_once("://")
            .and_then(|(_, rest)| rest.split('/').next())
            .unwrap_or("ely.by");
        format!("https://{origin}{location}")
    } else if location.contains("://") {
        location.to_owned()
    } else {
        let base = current
            .rsplit_once('/')
            .map(|(base, _)| base)
            .unwrap_or(current);
        format!("{base}/{location}")
    };
    let Some((scheme, rest)) = candidate.split_once("://") else {
        return Err(tf!("ely.error.unsupported_redirect", url = location));
    };
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return Err(tf!("ely.error.unsupported_redirect", url = location));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    let host = host
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if host != "ely.by" && !host.ends_with(".ely.by") {
        return Err(tf!("ely.error.unsupported_redirect", url = location));
    }
    if rest.is_empty() {
        return Err(tf!("ely.error.unsupported_redirect", url = location));
    }
    Ok(format!("https://{rest}"))
}

fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

pub fn load_cached_skin(account_id: &str) -> Option<Vec<u8>> {
    std::fs::read(skin_cache_path(account_id)).ok()
}

pub fn cache_skin(account_id: &str, bytes: &[u8]) -> Result<(), String> {
    replace_file_atomically(&skin_cache_path(account_id), bytes)
        .map_err(|error| tf!("ely.error.skin_cache_write", error = error))
}

pub fn remove_cached_skin(account_id: &str) {
    let _ = std::fs::remove_file(skin_cache_path(account_id));
}

pub fn has_valid_authlib_injector() -> bool {
    file_matches_sha256(&injector_path(), AUTH_LIB_SHA256)
}

pub fn start_cached_skin_service(
    account_id: &str,
    username: &str,
    skin_png: &[u8],
) -> Result<String, String> {
    compose_skin_preview(skin_png)?;
    let id = account_id.replace('-', "").to_ascii_lowercase();
    if id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(t("ely.error.offline_skin_profile_id").to_owned());
    }
    let profile = OfflineSkinProfile {
        id,
        username: username.to_owned(),
        skin_png: Arc::new(skin_png.to_vec()),
        texture_hash: sha256_hex(skin_png),
        model: offline_skin_model(skin_png),
    };
    if let Some(service) = OFFLINE_SKIN_SERVICE.get() {
        *service
            .profile
            .lock()
            .map_err(|_| t("ely.error.offline_skin_service").to_owned())? = profile;
        return Ok(service.base_url.clone());
    }

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| tf!("ely.error.offline_skin_start_failed", error = error))?;
    let port = listener
        .local_addr()
        .map_err(|error| tf!("ely.error.offline_skin_start_failed", error = error))?
        .port();
    listener
        .set_nonblocking(true)
        .map_err(|error| tf!("ely.error.offline_skin_start_failed", error = error))?;
    let profile = Arc::new(Mutex::new(profile));
    let thread_profile = Arc::clone(&profile);
    thread::Builder::new()
        .name("prp-offline-ely-skin".to_owned())
        .spawn(move || serve_cached_skin_requests(listener, thread_profile, port))
        .map_err(|error| tf!("ely.error.offline_skin_start_failed", error = error))?;

    let service = OfflineSkinService {
        base_url: format!("http://127.0.0.1:{port}"),
        profile,
    };
    let _ = OFFLINE_SKIN_SERVICE.set(service);
    let service = OFFLINE_SKIN_SERVICE
        .get()
        .ok_or_else(|| t("ely.error.offline_skin_service").to_owned())?;
    Ok(service.base_url.clone())
}

fn offline_skin_model(skin_png: &[u8]) -> &'static str {
    let Ok(skin) = image::load_from_memory(skin_png).map(image::DynamicImage::into_rgba8) else {
        return "default";
    };
    if skin.width() >= 64
        && skin.height() >= 64
        && skin.get_pixel(54, 20).0[3] == 0
        && skin.get_pixel(55, 20).0[3] == 0
    {
        "slim"
    } else {
        "default"
    }
}

fn serve_cached_skin_requests(
    listener: TcpListener,
    profile: Arc<Mutex<OfflineSkinProfile>>,
    port: u16,
) {
    loop {
        match listener.accept() {
            Ok((stream, _)) => handle_cached_skin_request(stream, &profile, port),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break,
        }
    }
}

fn handle_cached_skin_request(
    mut stream: TcpStream,
    profile: &Arc<Mutex<OfflineSkinProfile>>,
    port: u16,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut request = Vec::with_capacity(1024);
    let mut buffer = [0u8; 2048];
    while request.len() <= 16 * 1024 && !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(count) => request.extend_from_slice(&buffer[..count]),
        }
    }
    let Ok(request_text) = std::str::from_utf8(&request) else {
        write_http_response(&mut stream, 400, "text/plain", b"bad request");
        return;
    };
    let Some(path) = request_text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
    else {
        write_http_response(&mut stream, 400, "text/plain", b"bad request");
        return;
    };
    let path = path.split('?').next().unwrap_or(path);
    let Ok(profile) = profile.lock() else {
        write_http_response(&mut stream, 503, "text/plain", b"offline skin unavailable");
        return;
    };
    if path == "/" {
        let metadata = json!({
            "meta": {
                "serverName": "PRP cached Ely skin",
                "implementationName": "prplauncher",
                "implementationVersion": env!("CARGO_PKG_VERSION"),
                "feature.no_mojang_namespace": true,
                "feature.enable_profile_key": false
            },
            "serverRoutes": {
                "authserver.mojang.com": format!("//127.0.0.1:{port}/authserver"),
                "sessionserver.mojang.com": format!("//127.0.0.1:{port}/sessionserver"),
                "api.mojang.com": format!("//127.0.0.1:{port}/api"),
                "api.minecraftservices.com": format!("//127.0.0.1:{port}/minecraftservices")
            },
            "skinDomains": ["127.0.0.1"]
        });
        let body = serde_json::to_vec(&metadata).unwrap_or_default();
        write_http_response(&mut stream, 200, "application/json; charset=utf-8", &body);
        return;
    }
    let profile_path = format!("/sessionserver/session/minecraft/profile/{}", profile.id);
    if path.eq_ignore_ascii_case(&profile_path) {
        let body = cached_profile_response(&profile, &format!("http://127.0.0.1:{port}"));
        write_http_response(&mut stream, 200, "application/json; charset=utf-8", &body);
        return;
    }
    let texture_path = format!("/textures/{}.png", profile.texture_hash);
    if path == texture_path {
        write_http_response(&mut stream, 200, "image/png", &profile.skin_png);
        return;
    }
    if path == "/authserver/validate" {
        write_http_response(&mut stream, 204, "application/json", &[]);
        return;
    }
    write_http_response(&mut stream, 404, "text/plain", b"not found");
}

fn cached_profile_response(profile: &OfflineSkinProfile, base_url: &str) -> Vec<u8> {
    let textures = json!({
        "timestamp": SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
        "profileId": profile.id,
        "profileName": profile.username,
        "textures": {
            "SKIN": {
                "url": format!("{base_url}/textures/{}.png", profile.texture_hash),
                "metadata": {"model": profile.model}
            }
        }
    });
    let texture_value = serde_json::to_vec(&textures)
        .map(|bytes| base64_encode(&bytes))
        .unwrap_or_default();
    serde_json::to_vec(&json!({
        "id": profile.id,
        "name": profile.username,
        "properties": [{"name": "textures", "value": texture_value}]
    }))
    .unwrap_or_default()
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied();
        let third = chunk.get(2).copied();
        output.push(TABLE[(first >> 2) as usize] as char);
        output.push(
            TABLE[(((first & 0x03) << 4) | (second.unwrap_or_default() >> 4)) as usize] as char,
        );
        if let Some(second) = second {
            output.push(
                TABLE[(((second & 0x0f) << 2) | (third.unwrap_or_default() >> 6)) as usize] as char,
            );
        } else {
            output.push('=');
        }
        if let Some(third) = third {
            output.push(TABLE[(third & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

fn write_http_response(stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Service Unavailable",
    };
    let headers = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(headers.as_bytes());
    let _ = stream.write_all(body);
}

pub fn open_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(tf!("ely.error.unsupported_url", url = url));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|error| tf!("ely.error.open_browser", error = error))
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err(t("launcher.error.recycle_only_windows").to_owned())
    }
}

/// Writes `bytes` next to `path`, replacing the destination while keeping a
/// temporary backup in case the rename fails on Windows.
pub(crate) fn replace_file_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_file_name(format!(
        ".{file_name}.prplauncher.{}.{}.tmp",
        std::process::id(),
        sequence
    ));
    let backup = path.with_file_name(format!(
        ".{file_name}.prplauncher.{}.{}.bak",
        std::process::id(),
        sequence
    ));
    std::fs::write(&temporary, bytes)?;
    if path.exists() {
        if let Err(error) = std::fs::copy(path, &backup) {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        if let Err(error) = std::fs::remove_file(path) {
            let _ = std::fs::remove_file(&temporary);
            let _ = std::fs::remove_file(&backup);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(&temporary, path) {
            let _ = std::fs::copy(&backup, path);
            let _ = std::fs::remove_file(&temporary);
            let _ = std::fs::remove_file(&backup);
            return Err(error);
        }
        let _ = std::fs::remove_file(&backup);
        Ok(())
    } else {
        std::fs::rename(&temporary, path)
    }
}

pub fn compose_skin_preview(png_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let image = image::load_from_memory(png_bytes)
        .map_err(|error| tf!("ely.error.skin_decode", error = error))?
        .into_rgba8();
    compose_skin_rgba(
        image.as_raw(),
        image.width() as usize,
        image.height() as usize,
    )
}

fn compose_skin_rgba(pixels: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    if width < 64 || height < 32 || pixels.len() < width * height * 4 {
        return Err(t("ely.error.skin_size").to_owned());
    }
    let skin = SkinSource {
        pixels,
        width,
        height,
    };
    let modern = height >= 64;
    let slim = modern && skin.pixel(54, 20)[3] == 0 && skin.pixel(55, 20)[3] == 0;
    let mut canvas = [[0u8; 4]; SKIN_PREVIEW_WIDTH * SKIN_PREVIEW_HEIGHT];

    if modern {
        let arm_width = if slim { 3 } else { 4 };
        let right_arm_x = if slim { 1 } else { 0 };
        let left_arm_x = 12;
        skin.blit(&mut canvas, 44, 20, arm_width, 12, right_arm_x, 8, false);
        skin.blit(&mut canvas, 36, 52, arm_width, 12, left_arm_x, 8, false);
        skin.blit(&mut canvas, 4, 20, 4, 12, 4, 20, false);
        skin.blit(&mut canvas, 20, 52, 4, 12, 8, 20, false);
        skin.blit(&mut canvas, 20, 20, 8, 12, 4, 8, false);
        skin.blit(&mut canvas, 8, 8, 8, 8, 4, 0, false);

        skin.blit(&mut canvas, 44, 36, arm_width, 12, right_arm_x, 8, false);
        skin.blit(&mut canvas, 52, 52, arm_width, 12, left_arm_x, 8, false);
        skin.blit(&mut canvas, 4, 36, 4, 12, 4, 20, false);
        skin.blit(&mut canvas, 4, 52, 4, 12, 8, 20, false);
        skin.blit(&mut canvas, 20, 36, 8, 12, 4, 8, false);
        skin.blit(&mut canvas, 40, 8, 8, 8, 4, 0, false);
    } else {
        skin.blit(&mut canvas, 44, 20, 4, 12, 0, 8, false);
        skin.blit(&mut canvas, 44, 20, 4, 12, 12, 8, true);
        skin.blit(&mut canvas, 4, 20, 4, 12, 4, 20, false);
        skin.blit(&mut canvas, 4, 20, 4, 12, 8, 20, true);
        skin.blit(&mut canvas, 20, 20, 8, 12, 4, 8, false);
        skin.blit(&mut canvas, 8, 8, 8, 8, 4, 0, false);
        skin.blit(&mut canvas, 40, 8, 8, 8, 4, 0, false);
    }

    Ok(canvas
        .iter()
        .flat_map(|pixel| pixel.iter().copied())
        .collect())
}

pub fn fallback_skin_preview() -> Vec<u8> {
    let mut canvas = [[0u8; 4]; SKIN_PREVIEW_WIDTH * SKIN_PREVIEW_HEIGHT];
    let fill = |canvas: &mut [[u8; 4]; SKIN_PREVIEW_WIDTH * SKIN_PREVIEW_HEIGHT],
                x: usize,
                y: usize,
                width: usize,
                height: usize,
                color: [u8; 4]| {
        for row in y..(y + height).min(SKIN_PREVIEW_HEIGHT) {
            for column in x..(x + width).min(SKIN_PREVIEW_WIDTH) {
                canvas[row * SKIN_PREVIEW_WIDTH + column] = color;
            }
        }
    };
    let hair = [74, 52, 38, 255];
    let skin = [194, 142, 108, 255];
    let shirt = [0, 153, 160, 255];
    let sleeve = [0, 124, 134, 255];
    let pants = [54, 67, 158, 255];
    let shoes = [76, 76, 84, 255];
    fill(&mut canvas, 4, 0, 8, 2, hair);
    fill(&mut canvas, 4, 2, 8, 6, skin);
    fill(&mut canvas, 0, 8, 4, 4, sleeve);
    fill(&mut canvas, 0, 12, 4, 8, skin);
    fill(&mut canvas, 12, 8, 4, 4, sleeve);
    fill(&mut canvas, 12, 12, 4, 8, skin);
    fill(&mut canvas, 4, 8, 8, 12, shirt);
    fill(&mut canvas, 4, 20, 4, 10, pants);
    fill(&mut canvas, 8, 20, 4, 10, pants);
    fill(&mut canvas, 4, 30, 4, 2, shoes);
    fill(&mut canvas, 8, 30, 4, 2, shoes);
    canvas
        .iter()
        .flat_map(|pixel| pixel.iter().copied())
        .collect()
}

struct SkinSource<'a> {
    pixels: &'a [u8],
    width: usize,
    height: usize,
}

impl SkinSource<'_> {
    fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let offset = (y * self.width + x) * 4;
        [
            self.pixels[offset],
            self.pixels[offset + 1],
            self.pixels[offset + 2],
            self.pixels[offset + 3],
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn blit(
        &self,
        canvas: &mut [[u8; 4]; SKIN_PREVIEW_WIDTH * SKIN_PREVIEW_HEIGHT],
        source_x: usize,
        source_y: usize,
        width: usize,
        height: usize,
        target_x: usize,
        target_y: usize,
        mirror: bool,
    ) {
        for row in 0..height {
            for column in 0..width {
                let x = if mirror {
                    source_x + width - 1 - column
                } else {
                    source_x + column
                };
                let source = self.pixel(x, source_y + row);
                if source[3] == 0 {
                    continue;
                }
                let target_column = target_x + column;
                let target_row = target_y + row;
                if target_column >= SKIN_PREVIEW_WIDTH || target_row >= SKIN_PREVIEW_HEIGHT {
                    continue;
                }
                let target = &mut canvas[target_row * SKIN_PREVIEW_WIDTH + target_column];
                *target = blend_over(source, *target);
            }
        }
    }
}

fn blend_over(source: [u8; 4], destination: [u8; 4]) -> [u8; 4] {
    let source_alpha = source[3] as u32;
    if source_alpha == 255 || destination[3] == 0 {
        return source;
    }
    let destination_alpha = destination[3] as u32;
    let inverse_source = 255 - source_alpha;
    let weighted_destination = destination_alpha * inverse_source;
    let out_alpha = source_alpha * 255 + weighted_destination;
    if out_alpha == 0 {
        return [0; 4];
    }
    let channel = |index: usize| {
        ((source[index] as u32 * source_alpha * 255
            + destination[index] as u32 * weighted_destination)
            / out_alpha) as u8
    };
    [
        channel(0),
        channel(1),
        channel(2),
        ((out_alpha + 127) / 255) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemorySecretStore(Mutex<HashMap<String, String>>);

    impl crate::storage::accounts::SecretStore for MemorySecretStore {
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

    fn temp_path(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        env::temp_dir().join(format!(
            "prplauncher-ely-test-{}-{stamp}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn offline_authlib_profile_contains_a_local_cached_texture_url() {
        let profile = OfflineSkinProfile {
            id: "0123456789abcdef0123456789abcdef".to_owned(),
            username: "LocalPlayer".to_owned(),
            skin_png: Arc::new(vec![1, 2, 3]),
            texture_hash: "deadbeef".to_owned(),
            model: "slim",
        };
        let response: Value =
            serde_json::from_slice(&cached_profile_response(&profile, "http://127.0.0.1:43210"))
                .unwrap();
        let texture_data = response["properties"][0]["value"]
            .as_str()
            .expect("textures value is base64 encoded");
        let decoded = base64_decode_for_test(texture_data);
        let textures: Value = serde_json::from_slice(&decoded).unwrap();

        assert_eq!(response["id"], profile.id);
        assert_eq!(response["name"], profile.username);
        assert_eq!(
            textures["textures"]["SKIN"]["url"],
            "http://127.0.0.1:43210/textures/deadbeef.png"
        );
        assert_eq!(textures["textures"]["SKIN"]["metadata"]["model"], "slim");
    }

    fn request_cached_skin_service(host: &str, port: u16, path: &str) -> std::io::Result<Vec<u8>> {
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
        let mut last_error = None;
        for _ in 0..5 {
            let result: std::io::Result<Vec<u8>> = (|| {
                let mut stream = TcpStream::connect((host, port))?;
                stream.set_read_timeout(Some(Duration::from_secs(10)))?;
                stream.set_write_timeout(Some(Duration::from_secs(10)))?;
                stream.write_all(request.as_bytes())?;
                let mut response = Vec::new();
                stream.read_to_end(&mut response)?;
                Ok(response)
            })();
            match result {
                Ok(response) => return Ok(response),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::BrokenPipe
                            | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    last_error = Some(error);
                    thread::yield_now();
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or_else(|| std::io::Error::other("request retry budget exhausted")))
    }

    #[test]
    fn cached_skin_service_serves_profile_metadata_and_texture_bytes() {
        let image = image::RgbaImage::from_pixel(64, 64, image::Rgba([90, 120, 160, 255]));
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        let png = cursor.into_inner();
        let base_url =
            start_cached_skin_service("01234567-89ab-cdef-0123-456789abcdef", "LocalPlayer", &png)
                .unwrap();
        let address = base_url.strip_prefix("http://").unwrap();
        let (host, _) = address.split_once(':').unwrap();
        let port = address.split_once(':').unwrap().1.parse::<u16>().unwrap();
        assert_eq!(host, "127.0.0.1");

        let response = request_cached_skin_service(
            host,
            port,
            "/sessionserver/session/minecraft/profile/0123456789abcdef0123456789abcdef?unsigned=true",
        )
        .unwrap();
        let header_end = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap()
            + 4;
        let profile: Value = serde_json::from_slice(&response[header_end..]).unwrap();
        assert_eq!(profile["name"], "LocalPlayer");
        assert!(profile["properties"][0]["value"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));

        let texture_hash = sha256_hex(&png);
        let response =
            request_cached_skin_service(host, port, &format!("/textures/{texture_hash}.png"))
                .unwrap();
        let header_end = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap()
            + 4;
        assert_eq!(&response[header_end..], png);
    }

    fn base64_decode_for_test(value: &str) -> Vec<u8> {
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut output = Vec::new();
        let mut accumulator = 0u32;
        let mut bits = 0;
        for byte in value.bytes().take_while(|byte| *byte != b'=') {
            let index = alphabet
                .iter()
                .position(|candidate| *candidate == byte)
                .unwrap() as u32;
            accumulator = (accumulator << 6) | index;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                output.push((accumulator >> bits) as u8);
            }
        }
        output
    }

    #[test]
    fn base64_encoder_uses_standard_padding() {
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
    }

    #[test]
    fn client_token_is_a_unique_hex_identifier() {
        let first = generate_client_token();
        let second = generate_client_token();
        assert_eq!(first.len(), 40);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn accounts_round_trip_through_the_store_file() {
        let path = temp_path("accounts.json");
        let accounts = vec![
            ElyAccount {
                id: "0123456789abcdef0123456789abcdef".to_owned(),
                username: "FirstPlayer".to_owned(),
                login: "first@example.com".to_owned(),
                client_token: "client-one".to_owned(),
                access_token: "access-one".to_owned(),
            },
            ElyAccount {
                id: "fedcba9876543210fedcba9876543210".to_owned(),
                username: "SecondPlayer".to_owned(),
                login: "SecondPlayer".to_owned(),
                client_token: "client-two".to_owned(),
                access_token: "access-two".to_owned(),
            },
        ];
        let store = MemorySecretStore::default();
        save_accounts_to(&path, &accounts, &store).unwrap();
        let stored = std::fs::read_to_string(&path).unwrap();
        assert!(!stored.contains("access-one"));
        assert!(!stored.contains("client-one"));
        assert!(stored.contains("schema_version"));
        let loaded = load_accounts_from(&path, &store).unwrap();
        assert_eq!(loaded, accounts);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn legacy_plaintext_account_tokens_remain_readable() {
        let path = temp_path("legacy-accounts.json");
        std::fs::write(
            &path,
            br#"{"accounts":[{"id":"0123456789abcdef0123456789abcdef","username":"Player","client_token":"legacy-client","access_token":"legacy-access"}]}"#,
        )
        .unwrap();

        let store = MemorySecretStore::default();
        let loaded = load_accounts_from(&path, &store).unwrap();

        assert_eq!(loaded[0].client_token, "legacy-client");
        assert_eq!(loaded[0].access_token, "legacy-access");
        let migrated = std::fs::read_to_string(&path).unwrap();
        assert!(!migrated.contains("legacy-client"));
        assert!(!migrated.contains("legacy-access"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn missing_accounts_file_is_empty_not_an_error() {
        let path = temp_path("missing.json");
        let store = MemorySecretStore::default();
        assert!(load_accounts_from(&path, &store).unwrap().is_empty());
    }

    #[test]
    fn successful_authentication_builds_an_account() {
        let body = r#"{
            "accessToken":"token-123",
            "clientToken":"client-abc",
            "selectedProfile":{"id":"ABCDEF0123456789ABCDEF0123456789","name":"ElyPlayer"},
            "availableProfiles":[{"id":"ABCDEF0123456789ABCDEF0123456789","name":"ElyPlayer"}]
        }"#;
        let result =
            interpret_auth_response(200, body, "player@example.com", "fallback", false).unwrap();
        let ElyLoginResult::Success(account) = result else {
            panic!("expected a successful login");
        };
        assert_eq!(account.id, "abcdef0123456789abcdef0123456789");
        assert_eq!(account.username, "ElyPlayer");
        assert_eq!(account.login, "player@example.com");
        assert_eq!(account.client_token, "client-abc");
        assert_eq!(account.access_token, "token-123");
    }

    #[test]
    fn two_factor_challenge_is_detected() {
        let body = r#"{"error":"ForbiddenOperationException","errorMessage":"Account protected with two factor auth."}"#;
        let result = interpret_auth_response(401, body, "player", "client", false).unwrap();
        assert_eq!(result, ElyLoginResult::TwoFactorRequired);
    }

    #[test]
    fn wrong_password_and_wrong_totp_get_different_errors() {
        let body = r#"{"error":"ForbiddenOperationException","errorMessage":"Invalid credentials. Invalid email or password."}"#;
        let wrong_password =
            interpret_auth_response(401, body, "player", "client", false).unwrap_err();
        let wrong_code = interpret_auth_response(401, body, "player", "client", true).unwrap_err();
        assert_eq!(
            wrong_password,
            tf!(
                "ely.error.invalid_credentials",
                message = "Invalid credentials. Invalid email or password."
            )
        );
        assert_eq!(
            wrong_code,
            tf!(
                "ely.error.invalid_code",
                message = "Invalid credentials. Invalid email or password."
            )
        );
        assert_ne!(wrong_password, wrong_code);
    }

    #[test]
    fn nicknames_are_encoded_for_skin_urls() {
        assert_eq!(encode_path_segment("Player_01"), "Player_01");
        assert_eq!(encode_path_segment("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn skin_redirects_upgrade_to_https_on_ely_hosts() {
        let current = "https://skinsystem.ely.by/skins/Player.png";
        assert_eq!(
            normalize_skin_redirect(
                current,
                "http://ely.by/storage/skins/d635b42863c207aba929a9173c96802c.png"
            )
            .unwrap(),
            "https://ely.by/storage/skins/d635b42863c207aba929a9173c96802c.png"
        );
        assert_eq!(
            normalize_skin_redirect(current, "https://skinsystem.ely.by/skins/Other.png").unwrap(),
            "https://skinsystem.ely.by/skins/Other.png"
        );
        assert_eq!(
            normalize_skin_redirect("https://skinsystem.ely.by/a/b.png", "//ely.by/x.png").unwrap(),
            "https://ely.by/x.png"
        );
        assert_eq!(
            normalize_skin_redirect(current, "/storage/skins/x.png").unwrap(),
            "https://skinsystem.ely.by/storage/skins/x.png"
        );
        assert_eq!(
            normalize_skin_redirect(current, "storage/x.png").unwrap(),
            "https://skinsystem.ely.by/skins/storage/x.png"
        );
        assert_eq!(
            normalize_skin_redirect(current, "http://ELY.BY:443/x.png").unwrap(),
            "https://ELY.BY:443/x.png"
        );
    }

    #[test]
    fn skin_redirects_reject_foreign_hosts_and_schemes() {
        let current = "https://skinsystem.ely.by/skins/Player.png";
        for location in [
            "https://evil.example/skin.png",
            "http://evil.example/skin.png",
            "https://ely.by.evil.example/skin.png",
            "https://notely.by/skin.png",
            "ftp://ely.by/skin.png",
            "http://user@evil.example/skin.png",
        ] {
            assert!(
                normalize_skin_redirect(current, location).is_err(),
                "expected rejection for {location}"
            );
        }
    }

    #[test]
    fn skin_preview_extracts_front_parts_and_blends_hat_overlay() {
        let width = 64;
        let height = 64;
        let mut pixels = vec![0u8; width * height * 4];
        let set = |pixels: &mut Vec<u8>, x: usize, y: usize, color: [u8; 4]| {
            let offset = (y * width + x) * 4;
            pixels[offset..offset + 4].copy_from_slice(&color);
        };
        set(&mut pixels, 8, 8, [255, 0, 0, 255]);
        set(&mut pixels, 40, 8, [0, 0, 255, 128]);
        set(&mut pixels, 20, 20, [0, 255, 0, 255]);
        let preview = compose_skin_rgba(&pixels, width, height).unwrap();
        assert_eq!(preview.len(), SKIN_PREVIEW_WIDTH * SKIN_PREVIEW_HEIGHT * 4);
        let at = |x: usize, y: usize| {
            let offset = (y * SKIN_PREVIEW_WIDTH + x) * 4;
            [
                preview[offset],
                preview[offset + 1],
                preview[offset + 2],
                preview[offset + 3],
            ]
        };
        let head = at(4, 0);
        assert_eq!(head[3], 255);
        assert!(
            head[0] > 100 && head[2] > 100,
            "red and blue should blend: {head:?}"
        );
        assert_eq!(at(4, 8), [0, 255, 0, 255]);
    }

    #[test]
    fn legacy_skins_mirror_the_missing_left_limbs() {
        let width = 64;
        let height = 32;
        let mut pixels = vec![0u8; width * height * 4];
        let set = |pixels: &mut Vec<u8>, x: usize, y: usize, color: [u8; 4]| {
            let offset = (y * width + x) * 4;
            pixels[offset..offset + 4].copy_from_slice(&color);
        };
        set(&mut pixels, 4, 20, [10, 20, 30, 255]);
        let preview = compose_skin_rgba(&pixels, width, height).unwrap();
        let at = |x: usize, y: usize| {
            let offset = (y * SKIN_PREVIEW_WIDTH + x) * 4;
            [
                preview[offset],
                preview[offset + 1],
                preview[offset + 2],
                preview[offset + 3],
            ]
        };
        assert_eq!(at(4, 20), [10, 20, 30, 255]);
        assert_eq!(at(11, 20), [10, 20, 30, 255]);
    }

    #[test]
    fn fallback_preview_has_the_expected_size() {
        let preview = fallback_skin_preview();
        assert_eq!(preview.len(), SKIN_PREVIEW_WIDTH * SKIN_PREVIEW_HEIGHT * 4);
        assert!(preview.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0));
    }
}
