//! Small preference map separate from game state and save slots.
use std::collections::BTreeMap;
use std::path::PathBuf;

const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Default)]
pub(super) struct Settings {
    path: Option<PathBuf>,
    values: BTreeMap<String, String>,
}

impl Settings {
    pub fn load(dir: Option<PathBuf>) -> Self {
        let path = dir.map(|dir| dir.join("preferences").join("settings.json"));
        let values = path
            .as_ref()
            .and_then(|path| {
                let file = std::fs::File::open(path).ok()?;
                if file.metadata().ok()?.len() > MAX_BYTES as u64 {
                    return None;
                }
                serde_json::from_reader(std::io::BufReader::new(file)).ok()
            })
            .unwrap_or_default();
        Self { path, values }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.values.get(key).cloned()
    }

    pub fn set(&mut self, key: String, value: String) -> bool {
        if key.is_empty() || key.len() > 128 || value.len() > 4096 {
            return false;
        }
        if self.values.get(&key) == Some(&value) {
            return true;
        }
        let mut next = self.values.clone();
        next.insert(key, value);
        let Ok(data) = serde_json::to_vec(&next) else {
            return false;
        };
        if data.len() > MAX_BYTES {
            return false;
        }
        if let Some(path) = &self.path {
            let save = || -> std::io::Result<()> {
                use std::io::Write;
                let parent = path.parent().unwrap();
                std::fs::create_dir_all(parent)?;
                let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
                tmp.write_all(&data)?;
                tmp.as_file().sync_all()?;
                tmp.persist(path)?;
                Ok(())
            };
            if save().is_err() {
                return false;
            }
        }
        self.values = next;
        true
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
        assert!(prefs.set("jump".into(), "KeyJ".into()));
        assert!(!prefs.set("jump".into(), "x".repeat(4097)));
        let mut fresh = Settings::load(path);
        assert_eq!(fresh.get("jump").as_deref(), Some("KeyJ"));
        fresh.path = Some(dir.path().to_owned());
        assert!(!fresh.set("jump".into(), "Space".into()));
        assert_eq!(fresh.get("jump").as_deref(), Some("KeyJ"));
        assert_eq!(Settings::load(None).get("jump"), None);
    }
}
