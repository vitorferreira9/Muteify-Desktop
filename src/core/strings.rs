//! The app's words, read from `assets/strings*.xml`, which are compiled in. The files use
//! Android's format, so a text can be copied to or from Muteify for Android as it is.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

#[derive(Default)]
struct Table {
    strings: HashMap<String, String>,
    plurals: HashMap<String, HashMap<String, String>>,
}

static PORTUGUESE: AtomicBool = AtomicBool::new(false);

/// Languages the app can be shown in; `System` follows Windows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Language {
    System,
    English,
    Portuguese,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::System, Language::English, Language::Portuguese];
    pub fn tag(self) -> &'static str {
        match self {
            Language::System => "",
            Language::English => "en",
            Language::Portuguese => "pt-BR",
        }
    }
    pub fn from_tag(tag: &str) -> Self {
        match tag.get(..2) {
            Some("en") => Language::English,
            Some("pt") => Language::Portuguese,
            _ => Language::System,
        }
    }
    pub fn label(self) -> String {
        t(match self {
            Language::System => "language_system",
            Language::English => "language_english",
            Language::Portuguese => "language_portuguese",
        })
    }
}

pub fn set_language(language: Language) {
    let portuguese = match language {
        Language::English => false,
        Language::Portuguese => true,
        Language::System => sys_locale::get_locale().is_some_and(|l| l.to_lowercase().starts_with("pt")),
    };
    PORTUGUESE.store(portuguese, Ordering::Relaxed);
}

/// ISO code of the language shown now.
pub fn code() -> &'static str {
    if PORTUGUESE.load(Ordering::Relaxed) { "pt" } else { "en" }
}

fn tables() -> &'static (Table, Table) {
    static TABLES: OnceLock<(Table, Table)> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut english = Table::default();
        read(&mut english, include_str!("../../assets/strings.xml"));
        let mut portuguese = Table::default();
        read(&mut portuguese, include_str!("../../assets/strings-pt.xml"));
        (english, portuguese)
    })
}

fn read(table: &mut Table, xml: &str) {
    let doc = roxmltree::Document::parse(xml).expect("strings.xml is well formed");
    for node in doc.root_element().children().filter(|n| n.is_element()) {
        let Some(name) = node.attribute("name") else { continue };
        if node.tag_name().name() == "plurals" {
            let forms = node
                .children()
                .filter_map(|i| Some((i.attribute("quantity")?.to_string(), unescape(i.text().unwrap_or_default()))))
                .collect();
            table.plurals.insert(name.to_string(), forms);
        } else {
            table.strings.insert(name.to_string(), unescape(node.text().unwrap_or_default()));
        }
    }
}

/// Android's escapes: `\n`, `\'`, `\"`, `\@`; unescaped quotes only delimit.
fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                }
                Some(other) => out.push(other),
                None => {}
            },
            '"' => {}
            c => out.push(c),
        }
    }
    out
}

/// The string `key` in the current language, else in English.
pub fn t(key: &str) -> String {
    let (english, portuguese) = tables();
    let chosen = if code() == "pt" { portuguese.strings.get(key) } else { None };
    chosen.or_else(|| english.strings.get(key)).cloned().unwrap_or_else(|| {
        log::error!("missing string {key}");
        key.to_string()
    })
}

/// [`t`] with its `%1$s`, `%2$d`, `%2$02d` placeholders filled.
pub fn tf(key: &str, args: &[&dyn Display]) -> String {
    format(&t(key), args)
}

/// "1 song", "12 songs": the form of `key` that agrees with `count`.
pub fn plural(key: &str, count: i64) -> String {
    let (english, portuguese) = tables();
    let pt = code() == "pt";
    let one = if pt { count == 0 || count == 1 } else { count == 1 };
    let forms = if pt { portuguese.plurals.get(key) } else { None }.or_else(|| english.plurals.get(key));
    let text = forms.and_then(|f| f.get(if one { "one" } else { "other" }).or_else(|| f.get("other")));
    text.map(|text| format(text, &[&count])).unwrap_or_else(|| key.to_string())
}

fn format(text: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut next = 0;
    let mut rest = text;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(after) = rest.strip_prefix('%') {
            out.push('%');
            rest = after;
            continue;
        }
        let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(0);
        let spec = &rest[..end];
        let (index, width) = match spec.split_once('$') {
            Some((n, width)) => (n.parse::<usize>().unwrap_or(1) - 1, width),
            None => {
                next += 1;
                (next - 1, spec)
            }
        };
        if let Some(arg) = args.get(index) {
            match width.strip_prefix('0').and_then(|w| w.parse::<usize>().ok()) {
                Some(width) => out.push_str(&format!("{:0>width$}", arg.to_string())),
                None => out.push_str(&arg.to_string()),
            }
        }
        rest = rest.get(end + 1..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_placeholders() {
        assert_eq!(format("%1$d h %2$02d min", &[&2, &5]), "2 h 05 min");
        assert_eq!(format("Baixando %1$s… %2$d%%", &[&"1.0", &40]), "Baixando 1.0… 40%");
        assert_eq!(format("%d músicas", &[&3]), "3 músicas");
    }

    #[test]
    fn unescapes_android_text() {
        assert_eq!(unescape(r#"Mover \"%1$s\"\n"#), "Mover \"%1$s\"\n");
        assert_eq!(unescape(r"Today\'s"), "Today's");
    }

    #[test]
    fn every_portuguese_string_has_the_english_one() {
        let (english, portuguese) = tables();
        for key in portuguese.strings.keys() {
            assert!(english.strings.contains_key(key), "{key}");
        }
    }
}
