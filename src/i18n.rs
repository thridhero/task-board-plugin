//! Localization of everything the plugin says: the manifest catalog (used by
//! the IDE for the view and command titles), the plugin's own messages, and
//! the dictionary the web page renders from.
//!
//! One file per language; the English file is the source of every key, so a
//! partial translation falls back to English per key instead of showing a
//! missing string.

use std::collections::HashMap;
use std::sync::OnceLock;

use openidea_plugin::host;

pub const EN_JSON: &str = include_str!("../locales/en.json");
pub const ZH_CN_JSON: &str = include_str!("../locales/zh-CN.json");

/// Every language that ships a catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    ZhCn,
}

impl Lang {
    fn source(self) -> &'static str {
        match self {
            Self::En => EN_JSON,
            Self::ZhCn => ZH_CN_JSON,
        }
    }
}

fn dictionaries() -> &'static [HashMap<String, String>; 2] {
    static DICTIONARIES: OnceLock<[HashMap<String, String>; 2]> = OnceLock::new();
    DICTIONARIES.get_or_init(|| [parse(Lang::En.source()), parse(Lang::ZhCn.source())])
}

fn parse(json: &str) -> HashMap<String, String> {
    // The catalogs are embedded at build time and checked by the tests, so a
    // parse failure is a build defect; an empty map keeps the plugin running.
    serde_json::from_str(json).unwrap_or_default()
}

fn dictionary(lang: Lang) -> &'static HashMap<String, String> {
    &dictionaries()[if lang == Lang::En { 0 } else { 1 }]
}

/// The catalog for a locale tag: the exact tag, then the language part, then
/// any plain translation, English last.
pub fn lang_for(tag: &str) -> Lang {
    let normalized = tag.trim().replace('_', "-").to_ascii_lowercase();
    match normalized.split('-').next().unwrap_or_default() {
        "zh" => Lang::ZhCn,
        _ => Lang::En,
    }
}

/// Translates `key` for `tag`, falling back to English and then to the key.
pub fn t_at(tag: &str, key: &str) -> String {
    let lang = lang_for(tag);
    dictionary(lang)
        .get(key)
        .or_else(|| dictionary(Lang::En).get(key))
        .cloned()
        .unwrap_or_else(|| key.to_owned())
}

/// `t_at` with `{name}` placeholders replaced.
pub fn fmt_at(tag: &str, key: &str, pairs: &[(&str, &str)]) -> String {
    let mut text = t_at(tag, key);
    for (name, value) in pairs {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// The plugin's own messages, in the IDE's current language.
pub fn t(key: &str) -> String {
    t_at(&host::locale(), key)
}

/// The dictionary the page renders from: English first, then the translated
/// catalog of the current language over it.
pub fn page_strings(tag: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut map = serde_json::Map::with_capacity(256);
    for (key, value) in dictionary(Lang::En) {
        map.insert(key.clone(), serde_json::Value::String(value.clone()));
    }
    let lang = lang_for(tag);
    if lang != Lang::En {
        for (key, value) in dictionary(lang) {
            map.insert(key.clone(), serde_json::Value::String(value.clone()));
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn catalog(lang: Lang) -> HashMap<String, String> {
        serde_json::from_str(lang.source()).expect("the catalog is a JSON object of strings")
    }

    #[test]
    fn the_ide_language_selects_the_catalog() {
        assert_eq!(lang_for("zh-CN"), Lang::ZhCn);
        assert_eq!(lang_for("zh"), Lang::ZhCn, "the language part matches");
        assert_eq!(lang_for("zh_TW"), Lang::ZhCn, "a variant of zh matches");
        assert_eq!(lang_for(" ZH-cn "), Lang::ZhCn);
        assert_eq!(lang_for("en"), Lang::En);
        assert_eq!(lang_for("en-US"), Lang::En);
        assert_eq!(lang_for("de-DE"), Lang::En, "an unsupported language is the source");
        assert_eq!(lang_for(""), Lang::En);
    }

    #[test]
    fn both_catalogs_describe_the_same_keys() {
        let en: BTreeSet<String> = catalog(Lang::En).into_keys().collect();
        let zh: BTreeSet<String> = catalog(Lang::ZhCn).into_keys().collect();
        let missing_in_zh: Vec<&String> = en.difference(&zh).collect();
        let extra_in_zh: Vec<&String> = zh.difference(&en).collect();
        assert!(missing_in_zh.is_empty(), "missing from zh-CN: {missing_in_zh:?}");
        assert!(extra_in_zh.is_empty(), "not in en: {extra_in_zh:?}");
        assert!(!en.is_empty());
    }

    #[test]
    fn a_partial_translation_falls_back_to_english_per_key() {
        assert_eq!(t_at("de-DE", "ui.new"), "New task");
        assert_eq!(t_at("zh-CN", "ui.new"), "新建任务");
        assert_eq!(t_at("zh-CN", "no.such.key"), "no.such.key");
    }

    #[test]
    fn placeholders_are_replaced() {
        assert_eq!(fmt_at("en", "msg.status.idle", &[("total", "7")]), "7 tasks");
        assert_eq!(fmt_at("zh-CN", "msg.status.idle", &[("total", "7")]), "共 7 个任务");
    }

    #[test]
    fn the_page_dictionary_is_complete_in_either_language() {
        let english = page_strings("fr");
        assert_eq!(english.get("ui.new").and_then(|value| value.as_str()), Some("New task"));
        let chinese = page_strings("zh-CN");
        assert_eq!(chinese.get("ui.new").and_then(|value| value.as_str()), Some("新建任务"));
        assert!(chinese.len() >= english.len());
    }

    /// The pages may only use keys that ship, and a shipped `ui.` key no page
    /// uses is dead weight: both directions are checked here.
    #[test]
    fn the_pages_and_the_catalog_agree_on_every_ui_key() {
        let pages = [include_str!("../web/app.js"), include_str!("../web/detail.js")].join("\n");
        let used = ui_keys_in(&pages);
        let en = catalog(Lang::En);
        let zh = catalog(Lang::ZhCn);

        let mut unknown: Vec<&String> = used.iter().filter(|key| !en.contains_key(key.as_str())).collect();
        unknown.sort();
        assert!(unknown.is_empty(), "the pages use keys the catalog does not have: {unknown:?}");

        let mut unused: Vec<&String> =
            en.keys().filter(|key| key.starts_with("ui.") && !used.contains(*key)).collect();
        unused.sort();
        assert!(unused.is_empty(), "the catalog has ui. keys the pages never use: {unused:?}");

        for key in &used {
            let value = zh.get(key.as_str()).expect("translated");
            assert_ne!(value, key.as_str(), "{key} is untranslated");
        }
    }

    fn ui_keys_in(source: &str) -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        let bytes = source.as_bytes();
        let mut index = 0;
        while index + 3 < bytes.len() {
            if &bytes[index..index + 3] == b"ui." {
                let mut end = index + 3;
                while end < bytes.len() {
                    let byte = bytes[end];
                    if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.' {
                        end += 1;
                    } else {
                        break;
                    }
                }
                let key = source[index..end].trim_end_matches('.').to_owned();
                if key.len() > 3 {
                    keys.insert(key);
                }
                index = end;
            } else {
                index += 1;
            }
        }
        keys
    }

    /// The pages run in an opaque-origin frame without modals or storage.
    #[test]
    fn the_pages_never_reach_for_what_the_frame_does_not_have() {
        for page in [include_str!("../web/app.js"), include_str!("../web/detail.js")] {
            for forbidden in ["localStorage", "sessionStorage", "alert(", "confirm(", "prompt(", "document.cookie"] {
                assert!(!page.contains(forbidden), "a page must not use {forbidden}");
            }
        }
        let board = include_str!("../web/index.html");
        assert!(!board.contains("<script>"), "index.html uses external scripts only");
        assert!(!board.contains("src=\"/"), "the page loads its files by relative URL");
        let dialog = include_str!("../web/detail.html");
        assert!(!dialog.contains("<script>"), "detail.html uses external scripts only");
        assert!(!dialog.contains("src=\"/"), "the dialog loads its files by relative URL");
    }
}
