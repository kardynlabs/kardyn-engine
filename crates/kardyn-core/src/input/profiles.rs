//! Named digital input maps. Validation happens before any live state changes.
use super::*;

/// Versioned, portable preferences, independent of saves and replay logs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputProfiles {
    pub version: u32,
    pub active: String,
    pub profiles: BTreeMap<String, ActionBindings>,
}

impl InputState {
    fn valid_profile_name(name: &str) -> bool {
        !name.trim().is_empty() && name.len() <= 64 && !name.chars().any(char::is_control)
    }

    fn valid_profile(bindings: &ActionBindings) -> bool {
        bindings.len() <= 256
            && bindings
                .iter()
                .all(|(name, keys)| Self::valid_binding(name, keys) && !keys.is_empty())
    }

    fn store_active_profile(&mut self) {
        self.profiles
            .insert(self.active_profile.clone(), self.bindings.clone());
    }

    fn replace_profile_bindings(&mut self, bindings: ActionBindings) {
        for action in self.bindings.keys().chain(bindings.keys()) {
            if self.bindings.get(action) != bindings.get(action) {
                self.resynced_actions.insert(action.clone());
            }
        }
        self.bindings = bindings;
    }

    /// Define or replace a whole named map atomically. Replacing the active map applies immediately.
    pub fn define_profile(&mut self, name: String, bindings: ActionBindings) -> bool {
        if !Self::valid_profile_name(&name)
            || !Self::valid_profile(&bindings)
            || (self.profiles.len() >= 16 && !self.profiles.contains_key(&name))
        {
            return false;
        }
        self.store_active_profile();
        if self.active_profile == name {
            self.replace_profile_bindings(bindings.clone());
        }
        self.profiles.insert(name, bindings);
        true
    }

    /// Switch the whole map immediately. Changed actions have no press/release edge this tick.
    pub fn switch_profile(&mut self, name: &str) -> bool {
        if name == self.active_profile {
            return true;
        }
        let Some(bindings) = self.profiles.get(name).cloned() else {
            return false;
        };
        self.store_active_profile();
        self.replace_profile_bindings(bindings);
        self.active_profile = name.into();
        true
    }

    /// Change one action in any existing profile. An empty key list removes the action.
    pub fn rebind_profile(&mut self, profile: &str, action: String, keys: Vec<String>) -> bool {
        if !Self::valid_binding(&action, &keys) || !self.profiles.contains_key(profile) {
            return false;
        }
        if profile == self.active_profile {
            return self.bind_action(action, keys);
        }
        let mut bindings = self.profiles[profile].clone();
        if keys.is_empty() {
            bindings.remove(&action);
        } else {
            bindings.insert(action, keys);
        }
        self.define_profile(profile.into(), bindings)
    }

    pub fn active_profile(&self) -> &str {
        &self.active_profile
    }

    pub fn profile_names(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }

    pub fn export_profiles(&self) -> String {
        let mut profiles = self.profiles.clone();
        profiles.insert(self.active_profile.clone(), self.bindings.clone());
        serde_json::to_string(&InputProfiles {
            version: 1,
            active: self.active_profile.clone(),
            profiles,
        })
        .expect("input profiles contain only strings")
    }

    /// Replace all preferences atomically. Malformed, oversized, and unsupported documents are rejected.
    pub fn import_profiles(&mut self, json: &str) -> bool {
        if json.len() > 32 * 1024 * 1024 {
            return false;
        }
        let Ok(doc) = serde_json::from_str::<InputProfiles>(json) else {
            return false;
        };
        if doc.version != 1
            || doc.profiles.is_empty()
            || doc.profiles.len() > 16
            || !doc.profiles.contains_key(&doc.active)
            || doc
                .profiles
                .iter()
                .any(|(name, map)| !Self::valid_profile_name(name) || !Self::valid_profile(map))
        {
            return false;
        }
        self.replace_profile_bindings(doc.profiles[&doc.active].clone());
        self.active_profile = doc.active;
        self.profiles = doc.profiles;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn map(key: &str) -> ActionBindings {
        [("jump".into(), vec![key.into()])].into()
    }
    fn tick(input: &mut InputState, keys: &[&str]) {
        input.advance(keys.iter().map(|k| (*k).into()).collect(), BTreeMap::new());
    }

    #[test]
    fn profiles_switch_rebind_and_disconnect_across_ticks() {
        let mut i = InputState::new();
        assert!(i.define_profile("pad".into(), map("GamepadSouth")));
        assert!(i.define_profile("mouse".into(), map("MouseLeft")));
        assert!(i.bind_action("jump".into(), vec!["Space".into()]));
        tick(&mut i, &["Space", "GamepadSouth", "MouseLeft"]);
        assert_eq!(i.action_state("jump"), (true, false));
        assert!(i.switch_profile("pad"));
        assert_eq!(i.action_state("jump"), (true, true));
        tick(&mut i, &["Space", "MouseLeft"]); // controller disconnected
        assert_eq!(i.action_state("jump"), (false, true));
        tick(&mut i, &["Space", "MouseLeft"]);
        assert_eq!(i.action_state("jump"), (false, false));
        assert!(i.switch_profile("mouse"));
        assert_eq!(i.action_state("jump"), (true, true));
        assert!(i.rebind_profile("mouse", "jump".into(), vec!["KeyJ".into()]));
        assert_eq!(i.action_state("jump"), (false, false));
        tick(&mut i, &["KeyJ"]);
        assert_eq!(i.action_state("jump"), (true, false));
        tick(&mut i, &[]);
        assert_eq!(i.action_state("jump"), (false, true));
    }

    #[test]
    fn rebind_on_first_held_tick_does_not_create_press_and_noop_keeps_edges() {
        let mut i = InputState::new();
        tick(&mut i, &["KeyJ"]);
        assert!(i.bind_action("jump".into(), vec!["KeyJ".into()]));
        assert_eq!(i.action_state("jump"), (true, true));
        tick(&mut i, &[]);
        tick(&mut i, &["KeyJ"]);
        assert!(i.bind_action("jump".into(), vec!["KeyJ".into()]));
        assert_eq!(i.action_state("jump"), (true, false));
    }

    #[test]
    fn profile_action_and_key_limits_do_not_partially_mutate_state() {
        let mut i = InputState::new();
        for index in 1..16 {
            assert!(i.define_profile(format!("profile{index}"), BTreeMap::new()));
        }
        let full: ActionBindings = (0..256)
            .map(|n| (format!("action{n}"), vec!["Space".into()]))
            .collect();
        assert!(i.define_profile("default".into(), full));
        let before = i.clone();
        assert!(!i.define_profile("overflow".into(), BTreeMap::new()));
        assert!(!i.rebind_profile("default", "overflow".into(), vec!["Space".into()]));
        assert!(!i.rebind_profile("default", "action0".into(), vec!["Space".into(); 17]));
        assert!(!i.define_profile(" ".into(), BTreeMap::new()));
        assert!(!i.define_profile("x".repeat(65), BTreeMap::new()));
        assert_eq!(i, before);
        assert!(i.rebind_profile("default", "action0".into(), vec!["KeyJ".into()]));
        assert!(i.rebind_profile("default", "action0".into(), vec![]));
        assert!(i.rebind_profile("default", "new".into(), vec!["KeyN".into()]));
        let mut restored = InputState::new();
        assert!(restored.import_profiles(&i.export_profiles()));
        assert_eq!(restored.export_profiles(), i.export_profiles());
    }

    #[test]
    fn invalid_updates_are_atomic_and_exports_include_legacy_bindings() {
        let mut i = InputState::new();
        assert!(i.bind_action("jump".into(), vec!["Space".into()]));
        assert!(i.define_profile("pad".into(), map("GamepadSouth")));
        let before = i.clone();
        assert!(!i.define_profile("pad".into(), map("")));
        assert!(!i.switch_profile("missing"));
        assert!(!i.rebind_profile("pad", "".into(), vec!["KeyJ".into()]));
        for json in [
            "{}",
            "null",
            r#"{"version":2,"active":"default","profiles":{"default":{}}}"#,
            r#"{"version":1,"active":"missing","profiles":{"default":{}}}"#,
            r#"{"version":1,"active":"default","profiles":{"default":{"jump":[]}}}"#,
        ] {
            assert!(!i.import_profiles(json));
        }
        assert_eq!(i, before);
        let mut restored = InputState::new();
        assert!(restored.import_profiles(&i.export_profiles()));
        assert_eq!(restored.export_profiles(), i.export_profiles());
        assert!(restored.switch_profile("pad"));
        assert!(restored.rebind_profile("default", "jump".into(), vec!["KeyJ".into()]));
        assert!(restored.switch_profile("default"));
        tick(&mut restored, &["KeyJ"]);
        assert_eq!(restored.action_state("jump"), (true, false));
    }
}
