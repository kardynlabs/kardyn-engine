//! Two-bone IK inputs and the contact sampled at a simulation tick.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ground {
    pub above: f32,
    pub below: f32,
    #[serde(default)]
    pub offset: f32,
    #[serde(default = "aligned")]
    pub align: bool,
    #[serde(default = "all_layers")]
    pub layers: u32,
}

fn aligned() -> bool {
    true
}
fn all_layers() -> u32 {
    u32::MAX
}
fn full_weight() -> f32 {
    1.
}

/// The target and pole are points in the asset's coordinates before entity transforms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chain {
    pub root: String,
    pub mid: String,
    pub tip: String,
    pub pole: [f32; 3],
    #[serde(default = "full_weight")]
    pub weight: f32,
    pub target: Option<[f32; 3]>,
    pub ground: Option<Ground>,
}

impl Chain {
    pub const LIMIT: usize = 8;

    pub fn valid(&self) -> bool {
        let point = |value: [f32; 3]| value.iter().all(|n| n.abs() <= 1e6);
        (0.0..=1.0).contains(&self.weight)
            && point(self.pole)
            && [&self.root, &self.mid, &self.tip]
                .iter()
                .all(|n| !n.trim().is_empty() && n.len() <= 256)
            && self.root != self.mid
            && self.mid != self.tip
            && self.root != self.tip
            && match (&self.target, &self.ground) {
                (Some(goal), None) => point(*goal),
                (None, Some(g)) => {
                    (0.0..=1000.).contains(&g.above)
                        && (0.0..=1000.).contains(&g.below)
                        && g.above + g.below > 0.
                        && (0.0..=1000.).contains(&g.offset)
                        && g.layers != 0
                }
                _ => false,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    pub target: [f32; 3],
    pub normal: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Constraint {
    pub chain: Chain,
    pub contact: Option<Contact>,
}

impl Constraint {
    pub fn bit_eq(&self, rhs: &Self) -> bool {
        let bits = |v: [f32; 3]| v.map(f32::to_bits);
        let contact = |v: &Self| v.contact.as_ref().map(|c| (bits(c.target), bits(c.normal)));
        let probe = |v: &Self| {
            v.chain
                .ground
                .as_ref()
                .map(|g| bits([g.above, g.below, g.offset]))
        };
        self == rhs
            && self.chain.weight.to_bits() == rhs.chain.weight.to_bits()
            && bits(self.chain.pole) == bits(rhs.chain.pole)
            && self.chain.target.map(bits) == rhs.chain.target.map(bits)
            && contact(self) == contact(rhs)
            && probe(self) == probe(rhs)
    }
}
