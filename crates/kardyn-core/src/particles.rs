//! Optional native particle spawn, motion and lifetime controls.

use crate::{PhysicsMode, Vec3};
use serde::{Deserialize, Deserializer, Serialize};

/// An interior key at a normalized age strictly between 0 and 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveKey<T> {
    pub at: f32,
    pub value: T,
}

/// Shared authoring controls for continuous emitters and one-shot bursts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleProfile {
    /// Cone half-angle around the velocity axis. Omit for legacy spread.
    #[serde(
        alias = "coneDeg",
        deserialize_with = "read_angle",
        skip_serializing_if = "Option::is_none"
    )]
    pub cone_deg: Option<f32>,
    /// Acceleration in the particle's frame (world or camera).
    pub wind: [f32; 3],
    /// Exponential velocity decay in inverse seconds.
    pub drag: f32,
    #[serde(alias = "sizeCurve")]
    pub size_curve: Vec<CurveKey<f32>>,
    #[serde(alias = "colorCurve")]
    pub color_curve: Vec<CurveKey<[f32; 4]>>,
}

// Reject explicit null, including a non-finite JS number encoded by JSON.stringify.
fn read_angle<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f32>, D::Error> {
    f32::deserialize(d).map(Some)
}

fn valid_keys<T>(keys: &[CurveKey<T>], valid: impl Fn(&T) -> bool) -> bool {
    keys.len() <= 8
        && keys
            .iter()
            .all(|k| k.at > 0.0 && k.at < 1.0 && valid(&k.value))
        && keys.windows(2).all(|keys| keys[0].at < keys[1].at)
}

fn segment<T: Copy>(keys: &[CurveKey<T>], age: f32, start: T, end: T) -> (T, T, f32) {
    let mut left = CurveKey {
        at: 0.0,
        value: start,
    };
    for right in keys {
        if age < right.at {
            return (
                left.value,
                right.value,
                (age - left.at) / (right.at - left.at),
            );
        }
        left = *right;
    }
    (left.value, end, (age - left.at) / (1.0 - left.at))
}

impl ParticleProfile {
    pub fn is_valid_for(&self, velocity: [f32; 3], spread: f32, mode: PhysicsMode) -> bool {
        self.drag.is_finite()
            && self.drag >= 0.0
            && self.wind.iter().all(|v| v.is_finite())
            && valid_keys(&self.size_curve, |size| size.is_finite() && *size >= 0.0)
            && valid_keys(&self.color_curve, |color| {
                color.iter().all(|v| v.is_finite())
            })
            && self.cone_deg.is_none_or(|angle| {
                let axis = Vec3::from_array(velocity);
                (0.0..=180.0).contains(&angle)
                    && axis.try_normalize().is_some()
                    && spread >= 0.0
                    && (axis.length() + spread).is_finite()
                    && (mode == PhysicsMode::Mode3D || axis.z == 0.0)
            })
    }

    /// Use three independent uniform samples in [-1, 1] for direction and speed.
    /// Returns None for legacy spread. Validate the profile before spawning.
    pub fn sample_cone(
        &self,
        velocity: Vec3,
        spread: f32,
        mode: PhysicsMode,
        samples: Vec3,
    ) -> Option<Vec3> {
        let angle = self.cone_deg?.to_radians();
        let axis = velocity.try_normalize()?;
        let dir = if mode == PhysicsMode::Mode2D {
            let (sin, cos) = (angle * samples.x).sin_cos();
            axis * cos + Vec3::Z.cross(axis) * sin
        } else {
            // Uniform solid angle requires a uniform cosine, not a uniform angle.
            let cos = 1.0 - (samples.x + 1.0) * 0.5 * (1.0 - angle.cos());
            let radius = (1.0 - cos * cos).max(0.0).sqrt();
            let (sin_phi, cos_phi) = (samples.y * std::f32::consts::PI).sin_cos();
            let (u, v) = axis.any_orthonormal_pair();
            axis * cos + (u * cos_phi + v * sin_phi) * radius
        };
        Some(dir * (velocity.length() + samples.z * spread).max(0.0))
    }

    /// Apply after gravity and before advancing position.
    pub fn apply_forces(&self, velocity: Vec3, dt: f32) -> Vec3 {
        (velocity + Vec3::from_array(self.wind) * dt) * (-self.drag * dt).exp()
    }

    pub fn size_at(&self, age: f32, start: f32, end: f32) -> f32 {
        let (a, b, t) = segment(&self.size_curve, age.clamp(0.0, 1.0), start, end);
        a * (1.0 - t) + b * t
    }

    pub fn color_at(&self, age: f32, start: [f32; 4], end: [f32; 4]) -> [f32; 4] {
        let (a, b, t) = segment(&self.color_curve, age.clamp(0.0, 1.0), start, end);
        std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeterministicRng;

    #[test]
    fn cone_is_uniform_in_solid_angle_and_speed_is_independent() {
        let profile = ParticleProfile {
            cone_deg: Some(60.0),
            ..Default::default()
        };
        for axis in [Vec3::Y, -Vec3::Z, Vec3::ONE.normalize()] {
            let mut rng = DeterministicRng::from_seed(42);
            let mut sum = Vec3::ZERO;
            let mut total_speed = 0.0;
            for _ in 0..4096 {
                let samples = Vec3::from_array(std::array::from_fn(|_| rng.range_f32(-1.0, 1.0)));
                let v = profile
                    .sample_cone(axis * 2.0, 1.0, PhysicsMode::Mode3D, samples)
                    .unwrap();
                assert!((1.0..=3.0).contains(&v.length()));
                assert!(axis.dot(v.normalize()) >= 0.5 - 1e-6);
                sum += v.normalize();
                total_speed += v.length();
            }
            assert!((sum / 4096.0).distance(axis * 0.75) < 0.02);
            assert!((total_speed / 4096.0 - 2.0).abs() < 0.03);
        }
    }

    #[test]
    fn planar_cone_has_signed_angles_and_clamps_negative_speeds() {
        let profile = ParticleProfile {
            cone_deg: Some(90.0),
            ..Default::default()
        };
        let sample = |a, speed| {
            profile
                .sample_cone(Vec3::Y, 2.0, PhysicsMode::Mode2D, Vec3::new(a, 0.2, speed))
                .unwrap()
        };
        assert!(sample(1.0, 0.0).distance(-Vec3::X) < 1e-6);
        assert!(sample(-1.0, 0.0).distance(Vec3::X) < 1e-6);
        assert_eq!(sample(0.0, -1.0), Vec3::ZERO);
        assert!(!profile.is_valid_for([0.0, 0.0, 1.0], 0.0, PhysicsMode::Mode2D));
    }

    #[test]
    fn curves_reject_bad_keys_and_sample_both_endpoints() {
        let mut profile = ParticleProfile::default();
        let valid = |p: &ParticleProfile| p.is_valid_for([0.0; 3], 0.0, PhysicsMode::Mode3D);
        for times in [
            vec![0.0],
            vec![1.0],
            vec![f32::NAN],
            vec![0.5, 0.5],
            vec![0.5, 0.25],
            (1..=9).map(|i| i as f32 / 10.).collect(),
        ] {
            profile.size_curve = times
                .iter()
                .map(|&at| CurveKey { at, value: 1.0 })
                .collect();
            assert!(!valid(&profile));
        }
        profile.size_curve = vec![
            CurveKey {
                at: 0.25,
                value: 2.0,
            },
            CurveKey {
                at: 0.75,
                value: 1.0,
            },
        ];
        assert!(valid(&profile));
        let samples =
            [0.0, 0.125, 0.25, 0.5, 0.75, 0.875, 1.0].map(|age| profile.size_at(age, 1.0, 0.0));
        assert_eq!(samples, [1., 1.5, 2., 1.5, 1., 0.5, 0.]);
        profile.color_curve.push(CurveKey {
            at: 0.5,
            value: [f32::INFINITY; 4],
        });
        assert!(!valid(&profile));
    }
}
