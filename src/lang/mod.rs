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
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

#[derive(Deserialize)]
struct RawLanguage {
    meta: RawMeta,
    strings: HashMap<String, String>,
}

#[derive(Deserialize)]
struct RawMeta {
    name: String,
    minecraft: String,
}

#[derive(Clone, Debug)]
pub struct LanguageInfo {
    pub id: &'static str,
    pub name: String,
    pub minecraft: String,
}

struct LoadedLanguage {
    info: LanguageInfo,
    strings: HashMap<String, String>,
}

static LOADED: OnceLock<Vec<LoadedLanguage>> = OnceLock::new();
static CURRENT: OnceLock<RwLock<&'static str>> = OnceLock::new();
static EMPTY_FALLBACK: OnceLock<LoadedLanguage> = OnceLock::new();

fn loaded() -> &'static Vec<LoadedLanguage> {
    LOADED.get_or_init(|| {
        EMBEDDED_LANGUAGES
            .iter()
            .filter_map(|(id, json)| {
                let raw: RawLanguage = match serde_json::from_str(json) {
                    Ok(raw) => raw,
                    Err(error) => {
                        eprintln!("Invalid embedded language file src/lang/{id}.json: {error}");
                        return None;
                    }
                };
                Some(LoadedLanguage {
                    info: LanguageInfo {
                        id,
                        name: raw.meta.name,
                        minecraft: raw.meta.minecraft,
                    },
                    strings: raw.strings,
                })
            })
            .collect()
    })
}

fn fallback() -> &'static LoadedLanguage {
    loaded()
        .iter()
        .find(|language| language.info.id == "ru")
        .or_else(|| loaded().first())
        .unwrap_or_else(|| {
            EMPTY_FALLBACK.get_or_init(|| LoadedLanguage {
                info: LanguageInfo {
                    id: "en",
                    name: "English".to_owned(),
                    minecraft: "en_us".to_owned(),
                },
                strings: HashMap::new(),
            })
        })
}

pub fn available() -> Vec<LanguageInfo> {
    loaded()
        .iter()
        .map(|language| language.info.clone())
        .collect()
}

pub fn set_language(id: &str) {
    let resolved = loaded()
        .iter()
        .find(|language| language.info.id == id)
        .map(|language| language.info.id)
        .unwrap_or_else(detect_system_language);
    let current = CURRENT.get_or_init(|| RwLock::new(fallback().info.id));
    if let Ok(mut guard) = current.write() {
        *guard = resolved;
    }
}

pub fn current() -> &'static str {
    let current = CURRENT.get_or_init(|| RwLock::new(fallback().info.id));
    current
        .read()
        .map(|guard| *guard)
        .unwrap_or_else(|_| fallback().info.id)
}

/// Returns the translation for `key` in the selected language, falling back to
/// Russian and finally to the key itself.
pub fn t(key: &'static str) -> &'static str {
    let current_id = current();
    if let Some(value) = loaded()
        .iter()
        .find(|language| language.info.id == current_id)
        .and_then(|language| language.strings.get(key))
    {
        return value.as_str();
    }
    if let Some(value) = fallback().strings.get(key) {
        return value.as_str();
    }
    key
}

/// Minecraft language code (`options.txt` `lang:` entry) configured for the
/// given launcher language id.
pub fn minecraft_code(id: &str) -> &'static str {
    loaded()
        .iter()
        .find(|language| language.info.id == id)
        .or_else(|| Some(fallback()))
        .map(|language| language.info.minecraft.as_str())
        .unwrap_or("en_us")
}

/// Picks the launcher language from the Windows display language (or the
/// process locale on other platforms), defaulting to English.
pub fn detect_system_language() -> &'static str {
    if let Some(prefix) = system_locale_prefix() {
        if let Some(language) = loaded().iter().find(|language| language.info.id == prefix) {
            return language.info.id;
        }
    }
    loaded()
        .iter()
        .find(|language| language.info.id == "en")
        .map(|language| language.info.id)
        .unwrap_or_else(|| fallback().info.id)
}

#[cfg(windows)]
fn system_locale_prefix() -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultLocaleName(locale_name: *mut u16, locale_name_length: i32) -> i32;
    }
    const LOCALE_NAME_MAX_LENGTH: usize = 85;
    let mut buffer = [0u16; LOCALE_NAME_MAX_LENGTH];
    // SAFETY: the buffer is valid for writes of LOCALE_NAME_MAX_LENGTH UTF-16 units.
    let length = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    if length <= 1 {
        return None;
    }
    let name = String::from_utf16_lossy(&buffer[..length as usize - 1]);
    let prefix = name.split(['-', '_']).next()?.to_ascii_lowercase();
    (!prefix.is_empty()).then_some(prefix)
}

#[cfg(not(windows))]
fn system_locale_prefix() -> Option<String> {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            let prefix = value
                .split(['.', '_', '-'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !prefix.is_empty() {
                return Some(prefix);
            }
        }
    }
    None
}

/// Localized `format!` replacement: `tf!("key", name = value, ...)` substitutes
/// `{name}` placeholders inside the translated string.
macro_rules! tf {
    ($key:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        let mut __text = $crate::lang::t($key).to_owned();
        $(
            __text = __text.replace(
                concat!("{", stringify!($name), "}"),
                &format!("{}", $value),
            );
        )*
        __text
    }};
}

pub(crate) use tf;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_languages_parse_and_have_matching_keys() {
        let languages = loaded();
        assert!(!languages.is_empty());
        let reference = fallback();
        for language in languages {
            assert!(!language.info.name.trim().is_empty());
            assert!(!language.info.minecraft.trim().is_empty());
            for key in reference.strings.keys() {
                assert!(
                    language.strings.contains_key(key),
                    "language {} is missing key {key}",
                    language.info.id
                );
            }
            for key in language.strings.keys() {
                assert!(
                    reference.strings.contains_key(key),
                    "language {} has an extra key {key}",
                    language.info.id
                );
            }
        }
    }
}
