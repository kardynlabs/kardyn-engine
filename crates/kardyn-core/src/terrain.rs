//! Optional world-space surface styling for heightfield renderers.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainBand {
    /// World Y elevation or slope in degrees.
    pub at: f32,
    pub color: [f32; 3],
    #[serde(default = "full_strength")]
    pub strength: f32,
}

fn full_strength() -> f32 {
    1.0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainDesc {
    /// World X and Z distance per texture repetition.
    pub tile_size: Option<[f32; 2]>,
    pub heights: Vec<TerrainBand>,
    pub slopes: Vec<TerrainBand>,
}

impl TerrainDesc {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(tile) = self.tile_size {
            if tile.iter().any(|s| !s.is_finite() || *s < 0.0001) {
                return Err("tile_size must contain finite distances of at least 0.0001".into());
            }
        } else if self.heights.is_empty() && self.slopes.is_empty() {
            return Err("specify tile_size, heights or slopes".into());
        }
        for (name, bands) in [("heights", &self.heights), ("slopes", &self.slopes)] {
            if bands.len() > 16 {
                return Err(format!("{name} supports up to 16 bands"));
            }
            for (i, band) in bands.iter().enumerate() {
                if !band.at.is_finite() || (i > 0 && band.at <= bands[i - 1].at) {
                    return Err(format!(
                        "{name}[{i}].at must be finite and strictly increasing"
                    ));
                }
                if name == "slopes" && !(0.0..=90.0).contains(&band.at) {
                    return Err(format!("slopes[{i}].at must be in [0, 90] degrees"));
                }
                if !band
                    .color
                    .iter()
                    .chain([&band.strength])
                    .all(|v| (0.0..=1.0).contains(v))
                {
                    return Err(format!("{name}[{i}] color and strength must be in [0, 1]"));
                }
            }
        }
        Ok(())
    }

    /// Preserve all float bits and list boundaries for replay and mesh cache identity.
    pub fn bits(&self) -> impl Iterator<Item = u32> + '_ {
        [
            u32::from(self.tile_size.is_some()),
            self.heights.len() as u32,
            self.slopes.len() as u32,
        ]
        .into_iter()
        .chain(self.tile_size.into_iter().flatten().map(f32::to_bits))
        .chain(
            self.heights.iter().chain(&self.slopes).flat_map(|b| {
                [b.at, b.color[0], b.color[1], b.color[2], b.strength].map(f32::to_bits)
            }),
        )
    }
}
