//! OpenBveApi/Interface/Translations/Language/{Language,TranslationGroup,
//! TranslationString}.cs. Preserve group hierarchy in dotted keys.
use super::*;
use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct Language {
    pub code: String,
    pub name: String,
    strings: HashMap<String, String>,
}

impl Language {
    /// Read-only language pack with the adjacent en-US fallback when present.
    pub fn read(path: &Path) -> Result<Self> {
        let code = path
            .file_stem()
            .and_then(|p| p.to_str())
            .ok_or_else(|| invalid("missing language code"))?;
        let mut pack = Self::parse(code, &read(path)?)?;
        let fallback = path.with_file_name("en-US.xlf");
        if !code.eq_ignore_ascii_case("en-US") && fallback.is_file() {
            let english = Self::parse("en-US", &read(&fallback)?)?;
            for (key, value) in english.strings {
                pack.strings.entry(key).or_insert(value);
            }
        }
        Ok(pack)
    }
    pub fn parse(code: &str, source: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse(source)
            .map_err(|e| invalid(format!("{code} XLIFF: {e}")))?;
        let root = doc.root_element();
        if !root.has_tag_name("xliff") {
            return Err(invalid("expected xliff root"));
        }
        let mut units: HashMap<String, (String, bool)> = HashMap::new();
        for unit in root.descendants().filter(|n| n.has_tag_name("trans-unit")) {
            let mut path = unit
                .ancestors()
                .filter(|n| n.has_tag_name("group"))
                .map(|n| n.attribute("id").ok_or_else(|| invalid("missing group id")))
                .collect::<Result<Vec<_>>>()?;
            path.reverse();
            path.push(
                unit.attribute("id")
                    .ok_or_else(|| invalid("missing translation id"))?,
            );
            let key = path.join(".");
            let target = unit.children().find(|n| n.has_tag_name("target"));
            let Some(node) = target.or_else(|| unit.children().find(|n| n.has_tag_name("source")))
            else {
                continue;
            };
            let text = node
                .descendants()
                .filter(|n| n.is_text())
                .filter_map(|n| n.text())
                .collect::<String>()
                .replace("\\r\\n", "\r\n")
                .replace("\\n", "\r\n")
                .replace("\\x20", " ");
            // Duplicate units only supersede an untranslated entry with a target.
            if units
                .get(&key)
                .is_none_or(|(_, translated)| !*translated && target.is_some())
            {
                units.insert(key, (text, target.is_some()));
            }
        }
        let name = units
            .get("language.name")
            .map_or_else(|| code.to_owned(), |v| v.0.clone());
        Ok(Self {
            code: code.to_owned(),
            name,
            strings: units.into_iter().map(|(k, (text, _))| (k, text)).collect(),
        })
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.strings
            .get(key)
            .or_else(|| self.strings.get(&format!("openbve.{key}")))
            .map(String::as_str)
    }
}
