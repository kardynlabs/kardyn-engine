//! Scene-local data attached to generational entity handles and tick-delivered events.
use crate::EntityId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub type ComponentMap = BTreeMap<String, Value>;
const PER_ENTITY: usize = 64;
const TOTAL: usize = 8192;
const PER_TICK: usize = 256;

// Replay comparison preserves signed zeros without converting integer IDs to f64.
fn payload_bit_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) if a.is_f64() && b.is_f64() => {
            a.as_f64().map(f64::to_bits) == b.as_f64().map(f64::to_bits)
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| payload_bit_eq(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, x)| b.get(k).is_some_and(|y| payload_bit_eq(x, y)))
        }
        _ => a == b,
    }
}

pub(crate) fn first_component_diff<'a>(
    a: &'a BTreeMap<String, ComponentMap>,
    b: &'a BTreeMap<String, ComponentMap>,
) -> Option<&'a str> {
    let mut left = a.iter();
    let mut right = b.iter();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return None,
            (Some((id, _)), None) | (None, Some((id, _))) => return Some(id),
            (Some((id, x)), Some((other_id, y))) => {
                if id != other_id
                    || x.len() != y.len()
                    || !x
                        .iter()
                        .zip(y)
                        .all(|((k, v), (key, val))| k == key && payload_bit_eq(v, val))
                {
                    return Some(id.min(other_id));
                }
            }
        }
    }
}

fn valid_name(s: &str) -> bool {
    s.len() <= 128 && !s.trim().is_empty() && !s.chars().any(char::is_control)
}

fn valid_payload(value: &Value) -> bool {
    fn shallow(value: &Value, depth: usize) -> bool {
        match value {
            Value::Array(items) => depth < 16 && items.iter().all(|v| shallow(v, depth + 1)),
            Value::Object(map) => depth < 16 && map.values().all(|v| shallow(v, depth + 1)),
            _ => true,
        }
    }
    shallow(value, 0) && serde_json::to_vec(value).is_ok_and(|v| v.len() <= 4096)
}

fn valid_component(key: &str, value: &Value) -> bool {
    valid_name(key) && !value.is_null() && valid_payload(value)
}

fn valid_map(values: &ComponentMap) -> bool {
    !values.is_empty()
        && values.len() <= PER_ENTITY
        && values
            .iter()
            .all(|(key, value)| valid_component(key, value))
}

pub(crate) fn deserialize_components<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, ComponentMap>, D::Error> {
    let data = BTreeMap::<String, ComponentMap>::deserialize(deserializer)?;
    if data.values().map(BTreeMap::len).sum::<usize>() > TOTAL || !data.values().all(valid_map) {
        return Err(serde::de::Error::custom("invalid component snapshot"));
    }
    Ok(data)
}

/// The caller supplies live handles and clears their data on despawn.
#[derive(Default, Clone, Debug)]
pub struct Components {
    rows: BTreeMap<EntityId, ComponentMap>,
    count: usize,
}

impl Components {
    pub fn values(&self, id: EntityId) -> Option<&ComponentMap> {
        self.rows.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (EntityId, &ComponentMap)> {
        self.rows.iter().map(|(&id, values)| (id, values))
    }

    pub fn get(&self, id: EntityId, key: &str) -> Option<&Value> {
        self.values(id)?.get(key)
    }

    /// Replacing an existing value remains possible even when storage is full.
    pub fn set(&mut self, id: EntityId, key: String, value: Value) -> bool {
        if !valid_component(&key, &value) {
            return false;
        }
        if let Some(slot) = self.rows.get_mut(&id).and_then(|row| row.get_mut(&key)) {
            *slot = value;
            return true;
        }
        if self.count >= TOTAL || self.values(id).is_some_and(|row| row.len() >= PER_ENTITY) {
            return false;
        }
        self.rows.entry(id).or_default().insert(key, value);
        self.count += 1;
        true
    }

    pub fn remove(&mut self, id: EntityId, key: &str) -> bool {
        let Some(row) = self.rows.get_mut(&id) else {
            return false;
        };
        if row.remove(key).is_none() {
            return false;
        }
        self.count -= 1;
        if row.is_empty() {
            self.rows.remove(&id);
        }
        true
    }

    pub fn forget(&mut self, id: EntityId) {
        if let Some(row) = self.rows.remove(&id) {
            self.count -= row.len();
        }
    }

    /// Copy a complete component set to a fresh handle before initializing a scene.
    pub fn restore(&mut self, id: EntityId, values: ComponentMap) -> bool {
        if self.rows.contains_key(&id) || self.count + values.len() > TOTAL || !valid_map(&values) {
            return false;
        }
        self.count += values.len();
        self.rows.insert(id, values);
        true
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameEvent {
    /// Simulation tick at emission. Initialization may emit on tick zero.
    pub tick: u64,
    pub topic: String,
    pub payload: Value,
}

/// Events broadcast once, on the tick after emission. Reads are non-destructive.
#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "EventQueues")]
pub struct Events {
    current: Vec<GameEvent>,
    pending: Vec<GameEvent>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventQueues {
    current: Vec<GameEvent>,
    pending: Vec<GameEvent>,
}

impl TryFrom<EventQueues> for Events {
    type Error = &'static str;
    fn try_from(raw: EventQueues) -> Result<Self, Self::Error> {
        for queue in [&raw.current, &raw.pending] {
            if queue.len() > PER_TICK
                || queue
                    .iter()
                    .any(|e| !valid_name(&e.topic) || !valid_payload(&e.payload))
            {
                return Err("invalid event queue");
            }
        }
        Ok(Self {
            current: raw.current,
            pending: raw.pending,
        })
    }
}

impl Events {
    pub(crate) fn bit_eq(&self, other: &Self) -> bool {
        fn queue_eq(a: &[GameEvent], b: &[GameEvent]) -> bool {
            a.len() == b.len()
                && a.iter().zip(b).all(|(x, y)| {
                    x.tick == y.tick && x.topic == y.topic && payload_bit_eq(&x.payload, &y.payload)
                })
        }
        queue_eq(&self.current, &other.current) && queue_eq(&self.pending, &other.pending)
    }

    pub fn is_empty(&self) -> bool {
        self.current.is_empty() && self.pending.is_empty()
    }

    pub fn emit(&mut self, tick: u64, topic: String, payload: Value) -> bool {
        if self.pending.len() >= PER_TICK || !valid_name(&topic) || !valid_payload(&payload) {
            return false;
        }
        self.pending.push(GameEvent {
            tick,
            topic,
            payload,
        });
        true
    }

    pub fn advance(&mut self) {
        self.current.clear();
        std::mem::swap(&mut self.current, &mut self.pending);
    }

    pub fn read<'a>(&'a self, topic: Option<&'a str>) -> impl Iterator<Item = &'a GameEvent> {
        self.current
            .iter()
            .filter(move |e| topic.is_none_or(|t| e.topic == t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn entity_data_tracks_generations_and_restores_atomically() {
        let a = EntityId::new(4, 1);
        let b = EntityId::new(4, 2);
        let mut store = Components::default();
        assert!(store.set(a, "team".into(), json!({"friends": [1,2,3]})));
        assert!(store.get(b, "team").is_none());
        let data = store.values(a).unwrap().clone();
        let mut invalid = data.clone();
        invalid.insert("bad".into(), Value::Null);
        assert!(!store.restore(b, invalid));
        assert!(store.values(b).is_none());
        assert!(store.restore(b, data.clone()));
        assert!(!store.restore(b, data));
        store.forget(a);
        assert_eq!(store.get(b, "team").unwrap()["friends"], json!([1, 2, 3]));
        assert!(store.remove(b, "team"));
        assert!(!store.remove(b, "team"));
        assert!(store.iter().next().is_none());
    }

    #[test]
    fn component_limits_do_not_block_replacement_or_reclaiming_space() {
        let mut store = Components::default();
        let id = |i: usize| EntityId::new(i as u32, 1);
        for i in 0..TOTAL {
            assert!(store.set(id(i / PER_ENTITY), (i % PER_ENTITY).to_string(), json!(0)));
        }
        let other = id(TOTAL);
        assert!(!store.set(other, "extra".into(), json!(1)));
        assert!(store.set(id(0), "0".into(), json!(1)));
        assert!(!store.set(id(0), "0".into(), json!("a".repeat(4095))));
        assert_eq!(store.get(id(0), "0"), Some(&json!(1)));
        store.forget(id(1));
        assert!(!store.set(id(0), "extra".into(), json!(1)));
        assert!(store.set(other, "extra".into(), json!("a".repeat(4094))));
        let nested = (0..17).fold(json!(0), |v, _| json!([v]));
        assert!(!store.set(other, "deep".into(), nested));
    }

    #[test]
    fn events_are_bounded_per_tick_and_keep_pending_payloads_in_snapshots() {
        let mut bus = Events::default();
        assert!(!bus.emit(0, "\n".into(), json!(false)));
        assert!(!bus.emit(0, "é".repeat(65), json!(0)));
        for i in 0..PER_TICK {
            assert!(bus.emit(0, "test".into(), json!(i)));
        }
        assert!(!bus.emit(0, "extra".into(), Value::Null));
        assert!(bus.read(None).next().is_none());
        let snapshot = serde_json::to_value(&bus).unwrap();
        assert_eq!(
            serde_json::from_value::<Events>(snapshot.clone()).unwrap(),
            bus
        );
        let mut invalid = snapshot;
        invalid["pending"][0]["topic"] = json!("");
        assert!(serde_json::from_value::<Events>(invalid).is_err());
        bus.advance();
        assert!(bus.emit(1, "next".into(), Value::Null));
        assert_eq!(bus.read(Some("test")).count(), PER_TICK);
        assert_eq!(bus.read(None).last().unwrap().payload, json!(PER_TICK - 1));
        bus.advance();
        assert_eq!(bus.read(None).count(), 1);
        assert_eq!(bus.read(Some("test")).count(), 0);
        bus.advance();
        assert!(bus.is_empty());
    }
}
