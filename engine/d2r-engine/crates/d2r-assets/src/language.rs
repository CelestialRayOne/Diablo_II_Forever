//! The language of the texts. Every reader takes the English column of a string file, so for another language the file
//! arrives with that column already filled from the wanted one. A text without a translation stays English.

use std::sync::OnceLock;

use serde_json::Value;

const ENGLISH: &str = "enUS";
const STRINGS: &str = "data/local/lng/strings/";

/// The column of the string files and the name of the language in the font rows of the global layout.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("enUS", "English"),
    ("deDE", "German"),
    ("esES", "Spanish"),
    ("esMX", "Spanish Mexican"),
    ("frFR", "French"),
    ("itIT", "Italian"),
    ("jaJP", "Japanese"),
    ("koKR", "Korean"),
    ("plPL", "Polish"),
    ("ptBR", "Portuguese"),
    ("ruRU", "Russian"),
    ("zhCN", "Chinese"),
    ("zhTW", "Traditional Chinese"),
];

static LANGUAGE: OnceLock<&'static str> = OnceLock::new();

/// Sets the language for the rest of the process. The first call wins; an unknown language is English.
pub fn set(language: &str) {
    let known = LANGUAGES.iter().find(|(column, _)| *column == language).map_or(ENGLISH, |(column, _)| column);
    let _ = LANGUAGE.set(known);
}

pub fn current() -> &'static str {
    LANGUAGE.get().copied().unwrap_or(ENGLISH)
}

/// The name of the language in the font rows.
pub fn font_language() -> &'static str {
    LANGUAGES.iter().find(|(column, _)| *column == current()).map_or("English", |(_, name)| name)
}

/// The bytes of the game file `rel` in the current language.
pub(crate) fn localized(rel: &str, bytes: Vec<u8>) -> Vec<u8> {
    let language = current();
    if language == ENGLISH || !rel.replace('\\', "/").to_ascii_lowercase().starts_with(STRINGS) {
        return bytes;
    }
    translated(&bytes, language).unwrap_or(bytes)
}

fn translated(bytes: &[u8], language: &str) -> Option<Vec<u8>> {
    let text = String::from_utf8_lossy(bytes);
    let mut rows = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok()?;
    for row in rows.as_array_mut()? {
        if let Some(text) = row.get(language).and_then(Value::as_str).filter(|text| !text.trim().is_empty()).map(str::to_owned) {
            row[ENGLISH] = text.into();
        }
    }
    serde_json::to_vec(&rows).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wanted_column_replaces_the_english_one() {
        let file = "\u{feff}[{\"Key\":\"gld\",\"enUS\":\"Gold\",\"frFR\":\"Or\"},{\"Key\":\"key\",\"enUS\":\"Key\",\"frFR\":\" \"}]";
        let rows: Value = serde_json::from_slice(&translated(file.as_bytes(), "frFR").unwrap()).unwrap();
        assert_eq!((rows[0]["enUS"].as_str(), rows[1]["enUS"].as_str()), (Some("Or"), Some("Key")));
        assert_eq!(translated(b"{}", "frFR"), None, "another kind of file stays as it is");
        assert_eq!((current(), font_language()), ("enUS", "English"));
    }
}
