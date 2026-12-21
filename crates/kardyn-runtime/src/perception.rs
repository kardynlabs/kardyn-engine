use super::*;
use kardyn_script::SpatialQuery;

impl SimCore {
    pub(super) fn planar(&self, mut v: Vec3) -> Vec3 {
        if self.physics.mode() == PhysicsMode::Mode2D {
            v.z = 0.0;
        }
        v
    }

    pub(super) fn clear_segment(
        &self,
        from: Vec3,
        to: Vec3,
        exclude: Option<&str>,
        target: Option<EntityId>,
        layers: u32,
    ) -> bool {
        if !from.is_finite() || !to.is_finite() {
            return false;
        }
        if layers == 0 {
            return true;
        }
        let first = self.physics.first_obstacle(from, to, |id| {
            // Tilemap collision spans have no gameplay entity.
            let Some(&idx) = self.id_to_idx.get(&id) else {
                return layers & 1 != 0;
            };
            let rec = &self.entities[idx];
            Some(rec.name.as_str()) != exclude
                && (Some(id) == target
                    || rec.collider.as_ref().is_some_and(|c| c.layer & layers != 0))
        });
        match first {
            Ok(None) => true,
            Ok(Some(id)) => Some(id) == target,
            Err(_) => false,
        }
    }

    pub(super) fn perceive(&self, spec: SpatialQuery) -> Vec<String> {
        let center = self.planar(spec.origin.into());
        let excluded = spec.exclude.as_deref();
        let mask = spec.layers.unwrap_or(u32::MAX);
        if let Some(target) = spec.target {
            let Some(&idx) = self.name_to_idx.get(&target) else {
                return vec![];
            };
            let rec = &self.entities[idx];
            if excluded == Some(&target) {
                return vec![];
            }
            let end = self.planar(
                self.physics
                    .body_state(rec.id)
                    .map_or(rec.static_pos, |s| s.position),
            );
            return if self.clear_segment(center, end, excluded, Some(rec.id), mask) {
                vec![target]
            } else {
                vec![]
            };
        }
        let Some(radius) = spec.radius else {
            return vec![];
        };
        let cone = if let Some(direction) = spec.direction {
            let Some(dir) = self.planar(direction.into()).try_normalize() else {
                return vec![];
            };
            let Some(deg) = spec.half_angle_deg.filter(|v| (0.0..=180.0).contains(v)) else {
                return vec![];
            };
            Some((dir, deg.to_radians().cos()))
        } else {
            None
        };
        let mut hits = Vec::new();
        let Ok(ids) = self.physics.overlap_sphere(center, radius) else {
            return vec![];
        };
        for id in ids {
            let Some(&idx) = self.id_to_idx.get(&id) else {
                continue;
            };
            let rec = &self.entities[idx];
            if excluded == Some(&rec.name)
                || !rec.collider.as_ref().is_some_and(|c| c.layer & mask != 0)
            {
                continue;
            }
            let Some(state) = self.physics.body_state(id) else {
                continue;
            };
            let point = self.planar(state.position);
            let offset = point - center;
            let distance = offset.length_squared();
            if let Some((dir, cosine)) = cone {
                if distance > radius * radius || offset.dot(dir) < (cosine - 1e-6) * distance.sqrt()
                {
                    continue;
                }
                if !self.clear_segment(
                    center,
                    point,
                    excluded,
                    Some(id),
                    spec.occluders.unwrap_or(u32::MAX),
                ) {
                    continue;
                }
            }
            hits.push((distance, rec.name.as_str()));
        }
        hits.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        hits.into_iter().map(|(_, name)| name.to_owned()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perception_agrees_in_both_backends() {
        for mode in ["2d", "3d"] {
            let mut source = format!("[scene]\nname='perception'\nmode='{mode}'\n");
            for (name, x, y, layer, sensor) in [
                ("self", 0, 0, 2, false),
                ("right", 2, 2, 2, false),
                ("left", 2, -2, 2, false),
                ("blocked", 4, 0, 2, false),
                ("gate", 2, 0, 4, false),
                ("sensor", 1, 1, 8, true),
                ("behind", -2, 0, 2, false),
            ] {
                source.push_str(&format!(
                    r#"
[[entities]]
name="{name}"
transform={{position=[{x},{y},0]}}
body={{body_type="static"}}
collider={{shape="box",half_extents=[0.2,0.2,0.2], layer={layer}, is_sensor={sensor}}}
"#
                ));
            }
            let scene = Scene::from_toml_str(&source).unwrap();
            let sim = Simulation::from_scene(scene, Path::new(".")).unwrap();
            let query = |params: serde_json::Value| {
                let mut params = params;
                params["origin"] = serde_json::json!([0, 0, 0]);
                params["exclude"] = serde_json::json!("self");
                sim.core
                    .borrow()
                    .perceive(serde_json::from_value(params).unwrap())
            };
            let all = query(serde_json::json!({"radius":5,"layers":2}));
            assert_eq!(all, ["behind", "left", "right", "blocked"]);
            assert!(query(serde_json::json!({"radius":0.4})).is_empty());
            assert!(query(serde_json::json!({"radius":5,"layers":1})).is_empty());
            assert_eq!(
                query(
                    serde_json::json!({"direction":[1,0,0],"radius":5,"halfAngleDeg":45,"layers":2})
                ),
                ["left", "right"]
            );
            assert!(query(serde_json::json!({"target":"blocked"})).is_empty());
            assert_eq!(
                query(serde_json::json!({"target":"blocked","layers":2})),
                ["blocked"]
            );
            assert_eq!(query(serde_json::json!({"target":"right"})), ["right"]);
            assert!(query(serde_json::json!({"target":"missing"})).is_empty());
        }
    }
}
