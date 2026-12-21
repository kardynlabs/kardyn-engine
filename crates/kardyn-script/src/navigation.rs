use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NpcSpec {
    pub speed: f32,
    pub radius: f32,
    #[serde(default)]
    pub patrol: Vec<[f32; 3]>,
    pub follow: Option<String>,
    #[serde(default = "follow_distance")]
    pub follow_distance: f32,
    pub sight: Option<kardyn_core::combat::TargetArc>,
    pub attack: Option<kardyn_core::combat::MeleeSpec>,
    #[serde(default)]
    pub memory_ticks: u16,
    #[serde(default)]
    pub cooldown_ticks: u16,
    #[serde(default)]
    pub retreat_health: u32,
}

fn follow_distance() -> f32 {
    1.5
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum SurfaceSpec {
    #[serde(rename = "grid")]
    Grid {
        origin: [f32; 2],
        size: [usize; 2],
        cell_size: f32,
        #[serde(default)]
        blocked: Vec<[usize; 2]>,
    },
    #[serde(rename = "mesh")]
    Mesh {
        vertices: Vec<[f32; 3]>,
        triangles: Vec<[usize; 3]>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    ConfigureNpc {
        name: String,
        spec: Box<NpcSpec>,
    },
    StopNpc {
        name: String,
    },
    NpcState {
        name: String,
    },
    Configure {
        surface: SurfaceSpec,
    },
    Path {
        start: [f32; 3],
        goal: [f32; 3],
        #[serde(default)]
        radius: f32,
    },
    Destination {
        name: String,
        goal: [f32; 3],
        speed: f32,
        radius: f32,
    },
    Stop {
        name: String,
    },
    Status {
        name: String,
    },
}

#[derive(Serialize, Default)]
#[serde(untagged)]
pub enum Reply {
    Npc(kardyn_core::npc::NpcState),
    Success(bool),
    Path(Vec<[f32; 3]>),
    Status(&'static str),
    #[default]
    Unavailable,
}
