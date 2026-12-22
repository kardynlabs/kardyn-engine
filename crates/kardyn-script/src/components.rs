//! Requests for native entity data and tick-delivered gameplay events.
use kardyn_core::components::GameEvent;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    WatchImpacts {
        entity: String,
        spec: kardyn_core::impacts::ImpactSpec,
    },
    StopImpacts {
        entity: String,
    },
    Impact {
        entity: String,
    },
    Set {
        entity: String,
        key: String,
        value: Value,
    },
    Get {
        entity: String,
        key: String,
    },
    Has {
        entity: String,
        key: String,
    },
    Remove {
        entity: String,
        key: String,
    },
    Keys {
        entity: String,
    },
    Query {
        keys: Vec<String>,
    },
    Emit {
        topic: String,
        payload: Value,
    },
    Read {
        topic: Option<String>,
    },
}

#[derive(Default, Serialize)]
#[serde(untagged)]
pub enum Reply {
    Impact(Option<kardyn_core::impacts::Impact>),
    Success(bool),
    Data(Option<Value>),
    Names(Vec<String>),
    Events(Vec<GameEvent>),
    #[default]
    Unavailable,
}
