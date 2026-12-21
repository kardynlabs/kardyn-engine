//! Visual animation controls. The active base clip supplies the playback clock.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlendPoint {
    pub at: f32,
    pub clip: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlendTree {
    pub value: f32,
    pub points: Vec<BlendPoint>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationLayer {
    pub clip: String,
    pub bones: Vec<String>,
    #[serde(default)]
    pub descendants: bool,
    pub weight: f32,
    #[serde(default = "normal_speed")]
    pub speed: f32,
    #[serde(default)]
    pub offset: f32,
    #[serde(default = "looping")]
    pub looping: bool,
}

fn normal_speed() -> f32 {
    1.0
}
fn looping() -> bool {
    true
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationMix {
    #[serde(default)]
    pub tree: Option<BlendTree>,
    #[serde(default)]
    pub layers: Vec<AnimationLayer>,
}

// Preserve exact numeric inputs when comparing snapshots.
impl PartialEq for BlendPoint {
    fn eq(&self, other: &Self) -> bool {
        self.at.to_bits() == other.at.to_bits() && self.clip == other.clip
    }
}

impl PartialEq for BlendTree {
    fn eq(&self, other: &Self) -> bool {
        self.value.to_bits() == other.value.to_bits() && self.points == other.points
    }
}

impl PartialEq for AnimationLayer {
    fn eq(&self, other: &Self) -> bool {
        self.clip == other.clip
            && self.bones == other.bones
            && self.descendants == other.descendants
            && self.weight.to_bits() == other.weight.to_bits()
            && self.speed.to_bits() == other.speed.to_bits()
            && self.offset.to_bits() == other.offset.to_bits()
            && self.looping == other.looping
    }
}

fn valid_name(name: &str) -> bool {
    name.len() <= 128 && !name.trim().is_empty() && !name.chars().any(char::is_control)
}

impl AnimationMix {
    pub fn valid(&self) -> bool {
        (self.tree.is_some() || !self.layers.is_empty())
            && self.tree.as_ref().is_none_or(|tree| {
                tree.value.is_finite()
                    && (2..=16).contains(&tree.points.len())
                    && tree
                        .points
                        .iter()
                        .all(|p| p.at.is_finite() && valid_name(&p.clip))
                    && tree.points.windows(2).all(|pair| pair[0].at < pair[1].at)
            })
            && self.layers.len() <= 8
            && self.layers.iter().all(|layer| {
                valid_name(&layer.clip)
                    && (0.0..=1.0).contains(&layer.weight)
                    && layer.speed.is_finite()
                    && layer.speed >= 0.
                    && layer.offset.is_finite()
                    && (1..=64).contains(&layer.bones.len())
                    && layer.bones.iter().all(|bone| valid_name(bone))
            })
    }
}

impl BlendTree {
    /// The adjacent samples and weight of the right sample. Clamp outside the tree.
    pub fn bracket(&self) -> Option<(&str, &str, f32)> {
        let n = self.points.partition_point(|p| p.at < self.value);
        if n == 0 || n == self.points.len() || self.points[n].at == self.value {
            let p = self
                .points
                .get(n.min(self.points.len().saturating_sub(1)))?;
            return Some((&p.clip, &p.clip, 0.));
        }
        let a = &self.points[n - 1];
        let b = &self.points[n];
        let t = (f64::from(self.value) - f64::from(a.at)) / (f64::from(b.at) - f64::from(a.at));
        Some((&a.clip, &b.clip, t as f32))
    }
}
