//! Optional observation of competing requests from synchronous tick hooks.
use serde::Serialize;
use std::collections::BTreeMap;

const MAX_RESOURCES: usize = 256;

#[derive(Clone, Copy, Serialize)]
pub struct Caller {
    /// Zero-based index in the scene's scripts array, including entries without this hook.
    pub script_index: usize,
    pub hook: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
}

#[derive(Default)]
pub struct TickTrace {
    pub(super) active: Option<(usize, &'static str)>,
    requests: BTreeMap<(&'static str, String), (Caller, Option<Caller>)>,
    pub truncated: bool,
}

impl TickTrace {
    pub(super) fn record(&mut self, operation: &'static str, key: &str, accepted: Option<bool>) {
        let Some((script_index, hook)) = self.active else {
            return;
        };
        let caller = Caller {
            script_index,
            hook,
            accepted,
        };
        // Bound memory even if a script generates a new key for every call.
        if key.len() > 256 {
            self.truncated = true;
            return;
        }
        let resource = (operation, key.to_owned());
        if let Some((first, second)) = self.requests.get_mut(&resource) {
            if first.script_index != script_index && second.is_none() {
                *second = Some(caller);
            }
        } else if self.requests.len() < MAX_RESOURCES {
            self.requests.insert(resource, (caller, None));
        } else {
            self.truncated = true;
        }
    }

    pub fn conflicts(&self) -> impl Iterator<Item = (&'static str, &str, [Caller; 2])> {
        self.requests
            .iter()
            .filter_map(|((op, key), (first, second))| {
                Some((*op, key.as_str(), [*first, (*second)?]))
            })
    }
}
