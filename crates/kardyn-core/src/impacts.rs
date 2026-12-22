//! Fixed-tick reaction state for opted-in physics bodies.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImpactSpec {
    pub min_speed: f32,
    pub recovery_ticks: u16,
    /// A dedicated boolean parameter owned by the impact response.
    pub parameter: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Impact {
    pub tick: u64,
    pub other: String,
    pub speed: f32,
    pub point: [f32; 3],
    /// Unit normal directed into the reacting body.
    pub normal: [f32; 3],
    pub remaining_ticks: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactWatch {
    pub spec: ImpactSpec,
    pub current: Option<Impact>,
}

impl PartialEq for ImpactWatch {
    fn eq(&self, other: &Self) -> bool {
        self.spec.min_speed.to_bits() == other.spec.min_speed.to_bits()
            && self.spec.recovery_ticks == other.spec.recovery_ticks
            && self.spec.parameter == other.spec.parameter
            && match (&self.current, &other.current) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.tick == b.tick
                        && a.other == b.other
                        && a.speed.to_bits() == b.speed.to_bits()
                        && a.point.map(f32::to_bits) == b.point.map(f32::to_bits)
                        && a.normal.map(f32::to_bits) == b.normal.map(f32::to_bits)
                        && a.remaining_ticks == b.remaining_ticks
                }
                _ => false,
            }
    }
}
