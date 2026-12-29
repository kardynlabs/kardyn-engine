//! Small preference map separate from game state and save slots.
use super::storage::{self, PendingWrites, Target, UniqueMap};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use std::path::PathBuf;

const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub(super) struct Settings {
    root: Option<PathBuf>,
    values: BTreeMap<String, String>,
}

pub(super) fn decode(data: &str) -> Result<BTreeMap<String, String>> {
    ensure!(data.len() <= MAX_BYTES, "preferences exceed the size limit");
    let UniqueMap(values): UniqueMap<String> = serde_json::from_str(data)?;
    ensure!(
        values.iter().all(|(key, value)| valid_entry(key, value)),
        "preferences contain an invalid key or value"
    );
    Ok(values)
}

fn valid_entry(key: &str, value: &str) -> bool {
    !key.is_empty() && key.len() <= 128 && value.len() <= 4096
}

impl Settings {
    pub fn load(root: Option<PathBuf>) -> Self {
        let mut settings = Self {
            root,
            values: BTreeMap::new(),
        };
        if let Some(root) = &settings.root {
            let result = Target::Preferences
                .path(root)
                .and_then(|path| storage::read_text(&path, MAX_BYTES))
                .and_then(|data| data.as_deref().map(decode).transpose());
            // A transient read error must not permanently disable saving.
            // read_unchanged validates the destination again before every write.
            if let Ok(Some(values)) = result {
                settings.values = values;
            }
        }
        settings
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.values.get(key).cloned()
    }

    pub fn set(&mut self, key: String, value: String, writes: Option<&mut PendingWrites>) -> bool {
        if !valid_entry(&key, &value) {
            return false;
        }
        if self.values.get(&key) == Some(&value) {
            return true;
        }
        let mut next = self.values.clone();
        next.insert(key, value);
        let Ok(data) = serde_json::to_string(&next) else {
            return false;
        };
        if data.len() > MAX_BYTES {
            return false;
        }
        if let Some(root) = &self.root {
            let result = if let Some(writes) = writes {
                Target::Preferences.path(root).and_then(|path| {
                    let original = if !writes.contains(&path) {
                        self.read_unchanged(&path)?
                    } else {
                        None
                    };
                    writes.stage_preferences(root, data, original)
                })
            } else {
                storage::write(root, Target::Preferences, data.as_bytes(), true, |path| {
                    self.read_unchanged(path).map(|_| ())
                })
            };
            if result.is_err() {
                return false;
            }
        }
        self.values = next;
        true
    }

    fn read_unchanged(&self, path: &std::path::Path) -> Result<Option<String>> {
        let current = storage::read_text(path, MAX_BYTES)?;
        let values = current
            .as_deref()
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        ensure!(values == self.values, "preferences changed since loading");
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistent_preferences_are_bounded_and_failed_writes_preserve_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().to_owned());
        let mut prefs = Settings::load(path.clone());
        assert!(prefs.set("jump".into(), "KeyJ".into(), None));
        assert!(!prefs.set("jump".into(), "x".repeat(4097), None));
        let mut fresh = Settings::load(path);
        assert_eq!(fresh.get("jump").as_deref(), Some("KeyJ"));
        fresh.root = Some(dir.path().join("missing"));
        assert!(!fresh.set("jump".into(), "Space".into(), None));
        assert_eq!(fresh.get("jump").as_deref(), Some("KeyJ"));
        assert_eq!(Settings::load(None).get("jump"), None);
    }

    #[test]
    fn invalid_preferences_are_read_only_for_live_and_initialized_writes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = Target::Preferences.path(root).unwrap();
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        for bad in [
            b"{".to_vec(),
            br#"{"volume":"high","volume":"low"}"#.to_vec(),
            br#"{"volume":1}"#.to_vec(),
            br#"{"":"value"}"#.to_vec(),
            vec![b' '; MAX_BYTES + 1],
        ] {
            std::fs::write(&path, &bad).unwrap();
            let mut prefs = Settings::load(Some(root.to_owned()));
            assert_eq!(prefs.get("volume"), None);
            assert!(!prefs.set("volume".into(), "low".into(), None));
            assert!(!prefs.set(
                "volume".into(),
                "low".into(),
                Some(&mut PendingWrites::default())
            ));
            assert_eq!(std::fs::read(&path).unwrap(), bad);
        }
    }

    #[test]
    fn preferences_damaged_after_loading_or_staging_are_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = Target::Preferences.path(root).unwrap();
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        std::fs::write(&path, br#"{"volume":"high"}"#).unwrap();
        let mut live = Settings::load(Some(root.to_owned()));
        let mut initializing = live.clone();
        let mut writes = PendingWrites::default();
        assert!(initializing.set("volume".into(), "low".into(), Some(&mut writes)));
        std::fs::write(&path, "{").unwrap();
        assert!(!live.set("volume".into(), "low".into(), None));
        assert!(writes.commit(|_| Ok(())).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
        assert_eq!(live.get("volume").as_deref(), Some("high"));
    }
}
