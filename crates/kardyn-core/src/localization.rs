//! Deterministic, bounded localization independent of rendering and storage.
use serde::Deserialize;
use std::collections::BTreeMap;

pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;
pub const MAX_PARAMS_BYTES: usize = 64 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalizationConfig {
    pub fallback: String,
    pub locale: String,
    pub catalogs: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Clone)]
pub struct Localization {
    config: LocalizationConfig,
}

impl Default for Localization {
    fn default() -> Self {
        Self {
            config: LocalizationConfig {
                fallback: "en".into(),
                locale: "en".into(),
                catalogs: BTreeMap::new(),
            },
        }
    }
}

fn locale_tag(tag: &str) -> Option<String> {
    if tag.len() > 63 {
        return None;
    }
    let mut parts = tag.split('-');
    let language = parts.next()?;
    if !(2..=8).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    if parts.any(|p| p.is_empty() || p.len() > 8 || !p.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return None;
    }
    Some(tag.to_ascii_lowercase())
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 256 && !key.chars().any(char::is_control)
}

impl Localization {
    /// Replace all catalogs only after validating the entire request.
    pub fn configure(&mut self, config: LocalizationConfig) -> bool {
        let Some(locale) = locale_tag(&config.locale) else {
            return false;
        };
        let Some(fallback) = locale_tag(&config.fallback) else {
            return false;
        };
        if config.catalogs.len() > 32 {
            return false;
        }
        let mut catalogs = BTreeMap::new();
        let mut entries = 0usize;
        let mut bytes = 0usize;
        for (tag, catalog) in config.catalogs {
            let Some(tag) = locale_tag(&tag) else {
                return false;
            };
            entries = entries.saturating_add(catalog.len());
            if entries > 4096 {
                return false;
            }
            for (key, text) in &catalog {
                bytes = bytes.saturating_add(key.len()).saturating_add(text.len());
                if !valid_key(key) || text.len() > 8192 || bytes > 512 * 1024 {
                    return false;
                }
            }
            if catalogs.insert(tag, catalog).is_some() {
                return false;
            }
        }
        self.config = LocalizationConfig {
            locale,
            fallback,
            catalogs,
        };
        true
    }

    pub fn configure_json(&mut self, json: &str) -> bool {
        json.len() <= MAX_CONFIG_BYTES
            && serde_json::from_str(json).is_ok_and(|config| self.configure(config))
    }

    /// A valid locale need not have a catalog. Lookup will use the fallback.
    pub fn set_locale(&mut self, locale: &str) -> bool {
        let Some(locale) = locale_tag(locale) else {
            return false;
        };
        self.config.locale = locale;
        true
    }

    pub fn locale(&self) -> &str {
        &self.config.locale
    }

    /// Invalid parameters or oversized results return the literal key.
    /// Values inserted for placeholders are never parsed a second time.
    pub fn t(&self, key: &str, params: &BTreeMap<String, String>) -> String {
        if !valid_key(key) || params.len() > 64 {
            return key.into();
        }
        let mut size = 0usize;
        for (name, value) in params {
            size = size.saturating_add(name.len()).saturating_add(value.len());
            if !valid_key(name) || value.len() > 8192 || size > MAX_PARAMS_BYTES {
                return key.into();
            }
        }
        let locale = self.locale();
        let language = locale.split('-').next().unwrap_or(locale);
        let text = [locale, language, &self.config.fallback]
            .into_iter()
            .find_map(|tag| self.config.catalogs.get(tag).and_then(|c| c.get(key)));
        let Some(text) = text else {
            return key.into();
        };
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let tail = &rest[start + 1..];
            let Some(end) = tail.find('}') else {
                rest = &rest[start..];
                break;
            };
            let name = &tail[..end];
            if let Some(value) = params.get(name) {
                out.push_str(value);
            } else {
                out.push_str(&rest[start..start + end + 2]);
            }
            if out.len() > MAX_OUTPUT_BYTES {
                return key.into();
            }
            rest = &tail[end + 1..];
        }
        out.push_str(rest);
        if out.len() > MAX_OUTPUT_BYTES {
            key.into()
        } else {
            out
        }
    }

    pub fn t_json(&self, key: &str, json: &str) -> String {
        if json.len() > MAX_PARAMS_BYTES {
            return key.into();
        }
        match serde_json::from_str(json) {
            Ok(params) => self.t(key, &params),
            Err(_) => key.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localization_unicode_fallback_and_nonrecursive_interpolation() {
        let mut i = Localization::default();
        assert!(i.configure_json(r#"{"locale":"ES-mx","fallback":"en","catalogs":{"es-MX":{"region":"México"},"es":{"hello":"¡Hola {name}! {missing}","empty":""},"en":{"fallback":"日本語 🦊","hello":"Hi"}}}"#));
        assert_eq!(i.locale(), "es-mx");
        assert_eq!(i.t_json("region", "{}"), "México");
        assert_eq!(
            i.t_json("hello", r#"{"name":"علي {missing}","missing":"✓"}"#),
            "¡Hola علي {missing}! ✓"
        );
        assert_eq!(i.t_json("hello", r#"{"name":"你"}"#), "¡Hola 你! {missing}");
        assert_eq!(i.t_json("fallback", "{}"), "日本語 🦊");
        assert_eq!(i.t_json("empty", "{}"), "");
        assert_eq!(
            i.t_json("absent {name}", r#"{"name":"x"}"#),
            "absent {name}"
        );
        assert!(i.set_locale("fr-CA"));
        assert_eq!(i.t_json("hello", "{}"), "Hi");
    }

    #[test]
    fn localization_invalid_requests_are_atomic_and_bounded() {
        let mut i = Localization::default();
        assert!(i.configure_json(r#"{"locale":"es","fallback":"en","catalogs":{"es":{"x":"{a}{a}{a}{a}{a}{a}{a}{a}{a}"}}}"#));
        for json in [
            "null",
            "[]",
            r#"{"locale":"en","fallback":"en","catalogs":{"en":{"x":3}}}"#,
            r#"{"locale":"en","fallback":"en","catalogs":{"EN":{},"en":{}}}"#,
            r#"{"locale":"en","fallback":"en","catalogs":{},"other":0}"#,
        ] {
            assert!(!i.configure_json(json));
            assert_eq!(i.locale(), "es");
        }
        for locale in ["", "e", "en_US", "en-", "en--US", " español", "中文"] {
            assert!(!i.set_locale(locale));
            assert_eq!(i.locale(), "es");
        }
        let mut params = BTreeMap::from([("a".into(), "a".repeat(8192))]);
        assert_eq!(i.t("x", &params), "x");
        params.insert("a".into(), "🦊".into());
        assert_eq!(i.t("x", &params), "🦊".repeat(9));
        assert_eq!(i.t_json("x", r#"{"a":42}"#), "x");
        let config = LocalizationConfig {
            locale: "de".into(),
            fallback: "en".into(),
            catalogs: BTreeMap::from([(
                "de".into(),
                BTreeMap::from([("x".into(), "a".repeat(8193))]),
            )]),
        };
        assert!(!i.configure(config));
        assert_eq!(i.locale(), "es");
    }
    #[test]
    fn localization_aggregate_limits_preserve_previous_configuration() {
        let mut i = Localization::default();
        let config = |catalogs| LocalizationConfig {
            locale: "fr".into(),
            fallback: "en".into(),
            catalogs,
        };
        let too_many_locales = (0..33)
            .map(|n| (format!("en-{n}"), BTreeMap::new()))
            .collect();
        assert!(!i.configure(config(too_many_locales)));
        let entries = (0..4097).map(|n| (format!("key{n}"), "x".into())).collect();
        assert!(!i.configure(config(BTreeMap::from([("en".into(), entries)]))));
        let entries = (0..65)
            .map(|n| (format!("key{n}"), "x".repeat(8192)))
            .collect();
        assert!(!i.configure(config(BTreeMap::from([("en".into(), entries)]))));
        assert!(!i.configure_json(&" ".repeat(MAX_CONFIG_BYTES + 1)));
        assert_eq!(i.locale(), "en");
        assert!(i.configure_json(
            r#"{"locale":"en","fallback":"en","catalogs":{"en":{"key":"translated"}}}"#
        ));
        let params = (0..65).map(|n| (format!("p{n}"), "x".into())).collect();
        assert_eq!(i.t("key", &params), "key");
        let params = (0..9)
            .map(|n| (format!("p{n}"), "x".repeat(8192)))
            .collect();
        assert_eq!(i.t("key", &params), "key");
        assert_eq!(i.t_json("key", &" ".repeat(MAX_PARAMS_BYTES + 1)), "key");
    }
}
