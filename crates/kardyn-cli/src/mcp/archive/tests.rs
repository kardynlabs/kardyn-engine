use super::*;

fn assert_vec3_bits(actual: [f32; 3], expected: [f32; 3]) {
    assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits));
}

fn assert_vec4_bits(actual: [f32; 4], expected: [f32; 4]) {
    assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits));
}

fn assert_opt_f32_bits(actual: Option<f32>, expected: Option<f32>) {
    assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits));
}

fn assert_spawn_spec_bits(actual: &SpawnEntitySpec, expected: &SpawnEntitySpec) {
    assert_eq!(actual.mesh_source, expected.mesh_source);
    assert_eq!(actual.name, expected.name);
    assert_eq!(actual.tags, expected.tags);
    assert_vec3_bits(actual.position, expected.position);
    assert_vec3_bits(actual.rotation_deg, expected.rotation_deg);
    assert_eq!(actual.body_type, expected.body_type);
    assert_eq!(actual.mass.to_bits(), expected.mass.to_bits());
    assert_eq!(actual.friction.to_bits(), expected.friction.to_bits());
    assert_eq!(actual.restitution.to_bits(), expected.restitution.to_bits());
    assert_eq!(actual.fixed_rotation, expected.fixed_rotation);
    assert_eq!(actual.ccd, expected.ccd);
    assert_eq!(actual.shape, expected.shape);
    assert_eq!(
        actual.half_extents.map(|v| v.map(f32::to_bits)),
        expected.half_extents.map(|v| v.map(f32::to_bits))
    );
    assert_opt_f32_bits(actual.radius, expected.radius);
    assert_opt_f32_bits(actual.half_height, expected.half_height);
    assert_eq!(actual.layer, expected.layer);
    assert_eq!(actual.mask, expected.mask);
    assert_vec4_bits(actual.color, expected.color);
    assert_vec3_bits(actual.linear_velocity, expected.linear_velocity);
    assert_eq!(actual.parent, expected.parent);
    assert_eq!(actual.parent_bone, expected.parent_bone);
}

fn assert_op_bits(actual: &SessionOp, expected: &SessionOp) {
    match (actual, expected) {
        (SessionOp::StepTicks(a), SessionOp::StepTicks(b)) => assert_eq!(a, b),
        (
            SessionOp::StepWithInput {
                ticks: at,
                keys: ak,
                axes: aa,
            },
            SessionOp::StepWithInput {
                ticks: bt,
                keys: bk,
                axes: ba,
            },
        ) => {
            assert_eq!(at, bt);
            assert_eq!(ak, bk);
            let abits: Vec<(&String, u32)> = aa.iter().map(|(k, v)| (k, v.to_bits())).collect();
            let bbits: Vec<(&String, u32)> = ba.iter().map(|(k, v)| (k, v.to_bits())).collect();
            assert_eq!(abits, bbits);
        }
        (
            SessionOp::SetPosition {
                entity: ae,
                pos: ap,
            },
            SessionOp::SetPosition {
                entity: be,
                pos: bp,
            },
        ) => {
            assert_eq!(ae, be);
            assert_vec3_bits(*ap, *bp);
        }
        (
            SessionOp::SetVelocity {
                entity: ae,
                vel: av,
            },
            SessionOp::SetVelocity {
                entity: be,
                vel: bv,
            },
        ) => {
            assert_eq!(ae, be);
            assert_vec3_bits(*av, *bv);
        }
        (
            SessionOp::ApplyImpulse {
                entity: ae,
                impulse: actual_impulse,
            },
            SessionOp::ApplyImpulse {
                entity: be,
                impulse: expected_impulse,
            },
        ) => {
            assert_eq!(ae, be);
            assert_vec3_bits(*actual_impulse, *expected_impulse);
        }
        (SessionOp::SpawnEntity(a), SessionOp::SpawnEntity(b)) => {
            assert_spawn_spec_bits(a, b);
        }
        (SessionOp::DespawnEntity(a), SessionOp::DespawnEntity(b)) => assert_eq!(a, b),
        (SessionOp::ReloadScripts(a), SessionOp::ReloadScripts(b)) => assert_eq!(a, b),
        _ => panic!("mismatched replayed SessionOp variant"),
    }
}

fn owned_op(op: ReplayedOp<'_>) -> SessionOp {
    match op {
        ReplayedOp::StepTicks(t) => SessionOp::StepTicks(t),
        ReplayedOp::StepWithInput { ticks, keys, axes } => SessionOp::StepWithInput {
            ticks,
            keys: keys.clone(),
            axes: axes.clone(),
        },
        ReplayedOp::SetPosition { entity, pos } => SessionOp::SetPosition {
            entity: entity.to_owned(),
            pos,
        },
        ReplayedOp::SetVelocity { entity, vel } => SessionOp::SetVelocity {
            entity: entity.to_owned(),
            vel,
        },
        ReplayedOp::ApplyImpulse { entity, impulse } => SessionOp::ApplyImpulse {
            entity: entity.to_owned(),
            impulse,
        },
        ReplayedOp::SpawnEntity(spec) => SessionOp::SpawnEntity(Box::new(spec.into_owned())),
        ReplayedOp::DespawnEntity(entity) => SessionOp::DespawnEntity(entity.to_owned()),
        ReplayedOp::ReloadScripts(idx) => SessionOp::ReloadScripts(idx),
    }
}

#[test]
fn archive_round_trips_all_variants_and_exact_float_bits() {
    let subnormal = f32::from_bits(1);
    let one_ulp = f32::from_bits(1.0_f32.to_bits() + 1);
    let neg_zero = -0.0_f32;
    let full_spawn = SpawnEntitySpec {
        mesh_source: Some("crate_mesh".into()),
        name: "crate_01".into(),
        tags: vec!["prop".into(), "dynamic".into()],
        position: [neg_zero, subnormal, one_ulp],
        rotation_deg: [-180.0, 1.0_f32 / 3.0_f32, 0.12345_f32],
        body_type: Some("dynamic".into()),
        mass: f32::from_bits(0x3fc0_0001),
        friction: 0.33333334_f32,
        restitution: neg_zero,
        fixed_rotation: true,
        ccd: true,
        shape: Some("capsule".into()),
        half_extents: Some([0.25, f32::MIN_POSITIVE, f32::MAX]),
        radius: Some(one_ulp),
        half_height: Some(subnormal),
        layer: 0x0000_0005,
        mask: 0xFFFF_00FF,
        color: [0.1_f32, 0.2_f32, 0.3_f32, 1.0_f32],
        linear_velocity: [-f32::MIN_POSITIVE, f32::MIN, 0.0_f32],
        parent: Some("root".into()),
        parent_bone: Some("hand_r".into()),
    };
    let minimal_spawn = SpawnEntitySpec {
        mesh_source: None,
        name: "marker".into(),
        tags: Vec::new(),
        position: [0.0, 0.0, 0.0],
        rotation_deg: [0.0, 0.0, 0.0],
        body_type: None,
        mass: 1.0,
        friction: 0.5,
        restitution: 0.2,
        fixed_rotation: false,
        ccd: false,
        shape: None,
        half_extents: None,
        radius: None,
        half_height: None,
        layer: 1,
        mask: u32::MAX,
        color: [0.85, 0.85, 0.9, 1.0],
        linear_velocity: [0.0, 0.0, 0.0],
        parent: None,
        parent_bone: None,
    };

    let sample = vec![
        SessionOp::StepTicks(0),
        SessionOp::StepTicks(u64::MAX),
        SessionOp::StepWithInput {
            ticks: 1,
            keys: BTreeSet::new(),
            axes: BTreeMap::from([("zero".into(), 0.0_f32), ("sub".into(), subnormal)]),
        },
        SessionOp::StepWithInput {
            ticks: 3,
            keys: BTreeSet::from(["Space".into(), "KeyW".into()]),
            axes: BTreeMap::from([("zero".into(), neg_zero), ("ulp".into(), one_ulp)]),
        },
        SessionOp::SetPosition {
            entity: "crate_01".into(),
            pos: [neg_zero, one_ulp, subnormal],
        },
        SessionOp::SetVelocity {
            entity: "crate_01".into(),
            vel: [f32::MIN_POSITIVE, -f32::MIN_POSITIVE, 1.0_f32 / 7.0_f32],
        },
        SessionOp::ApplyImpulse {
            entity: "crate_01".into(),
            impulse: [0.12345_f32, -0.0_f32, f32::EPSILON],
        },
        SessionOp::SpawnEntity(Box::new(full_spawn)),
        SessionOp::SpawnEntity(Box::new(minimal_spawn)),
        SessionOp::DespawnEntity("marker".into()),
        SessionOp::ReloadScripts(0),
        SessionOp::ReloadScripts(42),
    ];

    let mut expected = Vec::with_capacity(RECENT_OPS * 2);
    let mut archive = ArchivedOps::default();
    let mut recent = Vec::new();
    for i in 0..RECENT_OPS * 2 {
        let op = sample[i % sample.len()].clone();
        expected.push(op.clone());
        recent.push(op);
        archive.make_room(&mut recent).unwrap();
    }
    assert!(recent.is_empty());
    assert!(archive.bytes > 0);

    // Uncommitted trailing bytes after a simulated interrupted spill must be ignored.
    let file = archive.file.as_mut().unwrap();
    file.seek(SeekFrom::Start(archive.bytes)).unwrap();
    file.write_all(b"partial-uncommitted-tail").unwrap();

    let mut replayed = Vec::with_capacity(expected.len());
    archive
        .replay(|op| {
            replayed.push(owned_op(op));
            Ok(())
        })
        .unwrap();
    assert_eq!(replayed.len(), expected.len());
    for (actual, want) in replayed.iter().zip(expected.iter()) {
        assert_op_bits(actual, want);
    }
}

#[test]
fn archive_rejects_truncated_and_corrupted_chunks() {
    let mut valid_ops = Vec::with_capacity(RECENT_OPS);
    for i in 0..RECENT_OPS {
        valid_ops.push(if i % 2 == 0 {
            SessionOp::SetPosition {
                entity: "box".into(),
                pos: [i as f32, 0.0, 0.0],
            }
        } else {
            SessionOp::StepWithInput {
                ticks: 1,
                keys: BTreeSet::from(["Space".into()]),
                axes: BTreeMap::from([("move".into(), 0.25)]),
            }
        });
    }
    let valid = encode_chunk(&valid_ops).unwrap();

    let replay_raw = |raw: &[u8], claimed_bytes: u64| -> Result<()> {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(raw).unwrap();
        let mut archive = ArchivedOps {
            file: Some(file),
            bytes: claimed_bytes,
            largest_payload: valid.len() - ARCHIVE_HEADER_LEN,
        };
        archive.replay(|_| Ok(()))
    };

    // Missing file with nonzero byte count.
    let mut missing = ArchivedOps {
        file: None,
        bytes: 8,
        ..Default::default()
    };
    assert!(missing.replay(|_| Ok(())).is_err());

    // Truncated header, bad magic, empty payload, oversized payload_len, truncated payload.
    assert!(replay_raw(&valid[..1], 1).is_err());
    assert!(replay_raw(&valid[..7], 7).is_err());
    assert!(replay_raw(&valid[..4], 8).is_err());

    let mut bad_magic = valid.clone();
    bad_magic[0..4].copy_from_slice(b"BAD!");
    assert!(replay_raw(&bad_magic, bad_magic.len() as u64).is_err());

    let mut zero_len = valid[..ARCHIVE_HEADER_LEN].to_vec();
    zero_len[4..8].copy_from_slice(&0u32.to_le_bytes());
    assert!(replay_raw(&zero_len, zero_len.len() as u64).is_err());

    let mut huge_len = valid.clone();
    huge_len[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(replay_raw(&huge_len, huge_len.len() as u64).is_err());

    let truncated_file = &valid[..valid.len() - 5];
    assert!(replay_raw(truncated_file, valid.len() as u64).is_err());

    let mut damaged = valid.clone();
    *damaged.last_mut().unwrap() ^= 1;
    let err = replay_raw(&damaged, damaged.len() as u64).unwrap_err();
    assert!(err.to_string().contains("checksum mismatch"));
    assert!(replay_raw(&valid, valid.len() as u64).is_ok());

    // Exercise the decoder directly so structural errors can't hide behind a checksum failure.
    let malformed = |payload: &[u8]| decode_chunk(payload, RECENT_OPS, |_| Ok(())).is_err();

    // Wrong op_count.
    let mut short_chunk = valid[ARCHIVE_HEADER_LEN..].to_vec();
    short_chunk[0..4].copy_from_slice(&((RECENT_OPS - 1) as u32).to_le_bytes());
    assert!(malformed(&short_chunk));

    // Invalid UTF-8 in string table.
    let mut bad_utf8 = Vec::new();
    push_u32(&mut bad_utf8, RECENT_OPS as u32);
    push_u32(&mut bad_utf8, 1);
    push_u32(&mut bad_utf8, 2);
    bad_utf8.extend_from_slice(&[0xFF, 0xFE]);
    assert!(malformed(&bad_utf8));

    // Out-of-range string index.
    let mut bad_str_idx = Vec::new();
    push_u32(&mut bad_str_idx, RECENT_OPS as u32);
    push_u32(&mut bad_str_idx, 0);
    push_u32(&mut bad_str_idx, 0);
    bad_str_idx.push(OP_DESPAWN_ENTITY);
    push_u32(&mut bad_str_idx, 0);
    assert!(malformed(&bad_str_idx));

    // Out-of-range input index.
    let mut bad_input_idx = Vec::new();
    push_u32(&mut bad_input_idx, RECENT_OPS as u32);
    push_u32(&mut bad_input_idx, 0);
    push_u32(&mut bad_input_idx, 0);
    bad_input_idx.push(OP_STEP_WITH_INPUT);
    push_u64(&mut bad_input_idx, 1);
    push_u32(&mut bad_input_idx, 0);
    assert!(malformed(&bad_input_idx));

    // Unknown op tag.
    let mut bad_tag = Vec::new();
    push_u32(&mut bad_tag, RECENT_OPS as u32);
    push_u32(&mut bad_tag, 0);
    push_u32(&mut bad_tag, 0);
    bad_tag.push(99);
    assert!(malformed(&bad_tag));

    // A spawn starts with an optional mesh name. Only 0 and 1 are valid flags.
    let mut bad_bool = Vec::new();
    push_u32(&mut bad_bool, RECENT_OPS as u32);
    push_u32(&mut bad_bool, 0);
    push_u32(&mut bad_bool, 0);
    bad_bool.extend_from_slice(&[OP_SPAWN_ENTITY, 2]);
    assert!(
        decode_chunk(&bad_bool, RECENT_OPS, |_| Ok(()))
            .unwrap_err()
            .to_string()
            .contains("invalid boolean")
    );

    // Trailing garbage byte inside an otherwise valid chunk payload.
    let mut trailing = valid[ARCHIVE_HEADER_LEN..].to_vec();
    trailing.push(0);
    assert!(malformed(&trailing));
}
