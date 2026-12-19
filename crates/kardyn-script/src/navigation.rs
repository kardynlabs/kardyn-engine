use serde::{Deserialize, Serialize};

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
    Success(bool),
    Path(Vec<[f32; 3]>),
    Status(&'static str),
    #[default]
    Unavailable,
}
