//! Render-only detail levels for rigid geometry.
use super::MeshSection;
use kardyn_core::EntityId;
use std::collections::HashSet;

pub(crate) fn reduce(section: &MeshSection) -> Option<MeshSection> {
    let count = section.indices.len();
    if count < 256 * 3 {
        return None;
    }
    let positions: Vec<_> = section.vertices.iter().flat_map(|v| v.position).collect();
    let mut indices = vec![0; count];
    let size = meshoptimizer::simplify(
        &mut indices,
        &section.indices,
        count,
        &positions,
        section.vertices.len(),
        12,
        count / 6 * 3,
        0.008,
        meshoptimizer::SIMPLIFY_LOCK_BORDER | meshoptimizer::SIMPLIFY_PERMISSIVE,
        None,
    )
    .ok()?;
    if size == 0 || size > count * 9 / 10 {
        return None;
    }
    indices.truncate(size);
    // Keep the original attributes of each surviving vertex, including UV seams.
    let mut remap = vec![u32::MAX; section.vertices.len()];
    let mut vertices = Vec::new();
    for index in &mut indices {
        let old = *index as usize;
        if remap[old] == u32::MAX {
            remap[old] = vertices.len() as u32;
            vertices.push(section.vertices[old]);
        }
        *index = remap[old];
    }
    Some(MeshSection {
        vertices,
        indices,
        ..section.clone()
    })
}

#[derive(Debug, Default)]
pub(crate) struct History {
    previous: HashSet<(EntityId, usize)>,
    current: HashSet<(EntityId, usize)>,
}

impl History {
    pub fn begin_frame(&mut self) {
        std::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
    }

    // Project at the nearest depth of the bounding sphere. Keep full detail inside it.
    pub fn projected(
        &mut self,
        key: (EntityId, usize),
        radius: f32,
        depth: f32,
        scale: f32,
    ) -> bool {
        depth > radius && self.select(key, radius * scale / (depth - radius))
    }

    fn select(&mut self, key: (EntityId, usize), diameter_px: f32) -> bool {
        if diameter_px < 80. || (diameter_px < 100. && self.previous.contains(&key)) {
            self.current.insert(key);
            true
        } else {
            false
        }
    }
}

#[test]
fn hysteresis_is_per_entity_and_expires_after_a_missing_frame() {
    let mut history = History::default();
    let key = (EntityId::new(1, 0), 2);
    for (pixels, expected) in [
        (101., false),
        (81., false),
        (79., true),
        (81., true),
        (99., true),
        (100., false),
        (90., false),
        (76., true),
    ] {
        history.begin_frame();
        assert_eq!(
            history.projected(key, 1., 1. + 1000. / pixels, 1000.),
            expected
        );
        assert!(!history.select((EntityId::new(2, 0), 2), 90.));
    }
    history.begin_frame();
    history.begin_frame();
    assert!(!history.select(key, 90.));
    assert!(!history.projected(key, 1., 0.5, 1000.));
}

#[test]
fn crate_reduction_preserves_source_and_compacts_indices() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/fps-3d/assets/case.glb");
    let (_, loaded) = super::AssetCache::new().load_gltf(&path).unwrap();
    let mut reduced = 0;
    for section in &loaded.sections {
        let original = section.indices.clone();
        if let Some(low) = reduce(section) {
            assert_eq!(section.indices, original);
            assert_eq!(low.indices.len() % 3, 0);
            assert!(low.indices.len() < original.len());
            assert!(
                low.indices
                    .iter()
                    .all(|&i| (i as usize) < low.vertices.len())
            );
            assert_eq!(low.indices, reduce(section).unwrap().indices);
            reduced += 1;
        }
    }
    assert!(reduced > 0);
}
