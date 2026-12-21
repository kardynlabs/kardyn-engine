//! Inventory requests from the gameplay bridge.
use kardyn_core::inventory::{Catalog, View};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Configure {
        owner: String,
        catalog: Catalog,
    },
    Add {
        owner: String,
        item: String,
        count: u32,
    },
    Remove {
        owner: String,
        item: String,
        count: u32,
    },
    Transfer {
        from: String,
        to: String,
        item: String,
        count: u32,
    },
    Equip {
        owner: String,
        slot: String,
        item: String,
    },
    Unequip {
        owner: String,
        slot: String,
    },
    Inspect {
        owner: String,
    },
    Count {
        owner: String,
        item: String,
    },
    Equipped {
        owner: String,
        slot: String,
    },
    Modifier {
        owner: String,
        key: String,
    },
}

#[derive(Default, Serialize)]
#[serde(untagged)]
pub enum Reply {
    Success(bool),
    Count(u32),
    Modifier(i32),
    Equipped(Option<String>),
    View(Option<View>),
    #[default]
    Unavailable,
}
