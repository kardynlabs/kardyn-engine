//! Private rollback file for a single MCP session. Each chunk is independent.
//! The header stores magic, payload length and SHA-256 of the payload.
//! The payload stores the operation count, string and input tables, then
//! tagged commands. Numeric fields are little-endian, including raw f32 bits.

use super::{RECENT_OPS, ReplayedOp, SessionOp, SpawnRef};
use anyhow::{Context, Result, ensure};
use kardyn_script::SpawnEntitySpec;
use ring::digest::{SHA256, digest};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom, Write};

#[cfg(test)]
mod tests;

const ARCHIVE_MAGIC: [u8; 4] = *b"KRO1";
const ARCHIVE_HEADER_LEN: usize = 8 + 32;

const OP_STEP_TICKS: u8 = 0;
const OP_STEP_WITH_INPUT: u8 = 1;
const OP_SET_POSITION: u8 = 2;
const OP_SET_VELOCITY: u8 = 3;
const OP_APPLY_IMPULSE: u8 = 4;
const OP_SPAWN_ENTITY: u8 = 5;
const OP_DESPAWN_ENTITY: u8 = 6;
const OP_RELOAD_SCRIPTS: u8 = 7;

type InputKey = (Vec<u32>, Vec<(u32, u32)>);

#[derive(Default)]
struct InputTableBuilder {
    index: HashMap<InputKey, u32>,
    entries: Vec<InputKey>,
}

impl InputTableBuilder {
    fn intern<'a>(
        &mut self,
        strings: &mut StringTableBuilder<'a>,
        keys: &'a BTreeSet<String>,
        axes: &'a BTreeMap<String, f32>,
    ) -> Result<u32> {
        let mut key_ids = Vec::with_capacity(keys.len());
        for key in keys {
            key_ids.push(strings.intern(key)?);
        }
        let mut axis_entries = Vec::with_capacity(axes.len());
        for (name, val) in axes {
            axis_entries.push((strings.intern(name)?, val.to_bits()));
        }
        let entry = (key_ids, axis_entries);
        if let Some(&id) = self.index.get(&entry) {
            return Ok(id);
        }
        let id = u32::try_from(self.entries.len())
            .map_err(|_| anyhow::anyhow!("rollback archive input table overflow"))?;
        self.index.insert(entry.clone(), id);
        self.entries.push(entry);
        Ok(id)
    }
}

#[derive(Default)]
struct StringTableBuilder<'a> {
    index: HashMap<&'a str, u32>,
    strings: Vec<&'a str>,
}

impl<'a> StringTableBuilder<'a> {
    fn intern(&mut self, s: &'a str) -> Result<u32> {
        if let Some(&id) = self.index.get(s) {
            return Ok(id);
        }
        let id = u32::try_from(self.strings.len())
            .map_err(|_| anyhow::anyhow!("rollback archive string table overflow"))?;
        self.strings.push(s);
        self.index.insert(s, id);
        Ok(id)
    }
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_f32(buf: &mut Vec<u8>, v: f32) {
    push_u32(buf, v.to_bits());
}

fn push_vec3(buf: &mut Vec<u8>, v: [f32; 3]) {
    for component in v {
        push_f32(buf, component);
    }
}

fn push_vec4(buf: &mut Vec<u8>, v: [f32; 4]) {
    for component in v {
        push_f32(buf, component);
    }
}

fn push_len(buf: &mut Vec<u8>, len: usize) -> Result<()> {
    let n =
        u32::try_from(len).map_err(|_| anyhow::anyhow!("rollback archive length exceeds u32"))?;
    push_u32(buf, n);
    Ok(())
}

fn push_opt_str<'a>(
    buf: &mut Vec<u8>,
    strings: &mut StringTableBuilder<'a>,
    value: &'a Option<String>,
) -> Result<()> {
    match value {
        None => buf.push(0),
        Some(s) => {
            buf.push(1);
            let id = strings.intern(s)?;
            push_u32(buf, id);
        }
    }
    Ok(())
}

fn push_opt_f32(buf: &mut Vec<u8>, value: Option<f32>) {
    match value {
        None => buf.push(0),
        Some(v) => {
            buf.push(1);
            push_f32(buf, v);
        }
    }
}

fn push_opt_vec3(buf: &mut Vec<u8>, value: Option<[f32; 3]>) {
    match value {
        None => buf.push(0),
        Some(v) => {
            buf.push(1);
            push_vec3(buf, v);
        }
    }
}

fn encode_spawn_spec<'a>(
    buf: &mut Vec<u8>,
    strings: &mut StringTableBuilder<'a>,
    spec: &'a SpawnEntitySpec,
) -> Result<()> {
    let SpawnEntitySpec {
        mesh_source,
        name,
        tags,
        position,
        rotation_deg,
        body_type,
        mass,
        friction,
        restitution,
        fixed_rotation,
        ccd,
        shape,
        half_extents,
        radius,
        half_height,
        layer,
        mask,
        color,
        linear_velocity,
        parent,
        parent_bone,
    } = spec;

    push_opt_str(buf, strings, mesh_source)?;
    let name_id = strings.intern(name)?;
    push_u32(buf, name_id);
    push_len(buf, tags.len())?;
    for tag in tags {
        let tag_id = strings.intern(tag)?;
        push_u32(buf, tag_id);
    }
    push_vec3(buf, *position);
    push_vec3(buf, *rotation_deg);
    push_opt_str(buf, strings, body_type)?;
    push_f32(buf, *mass);
    push_f32(buf, *friction);
    push_f32(buf, *restitution);
    buf.push(u8::from(*fixed_rotation));
    buf.push(u8::from(*ccd));
    push_opt_str(buf, strings, shape)?;
    push_opt_vec3(buf, *half_extents);
    push_opt_f32(buf, *radius);
    push_opt_f32(buf, *half_height);
    push_u32(buf, *layer);
    push_u32(buf, *mask);
    push_vec4(buf, *color);
    push_vec3(buf, *linear_velocity);
    push_opt_str(buf, strings, parent)?;
    push_opt_str(buf, strings, parent_bone)?;
    Ok(())
}

fn encode_chunk(ops: &[SessionOp]) -> Result<Vec<u8>> {
    let mut strings = StringTableBuilder::default();
    let mut inputs = InputTableBuilder::default();
    let mut body = Vec::with_capacity(ops.len() * 17);
    for op in ops {
        match op {
            SessionOp::StepTicks(ticks) => {
                body.push(OP_STEP_TICKS);
                push_u64(&mut body, *ticks);
            }
            SessionOp::StepWithInput { ticks, keys, axes } => {
                body.push(OP_STEP_WITH_INPUT);
                push_u64(&mut body, *ticks);
                let input_id = inputs.intern(&mut strings, keys, axes)?;
                push_u32(&mut body, input_id);
            }
            SessionOp::SetPosition { entity, pos } => {
                body.push(OP_SET_POSITION);
                let id = strings.intern(entity)?;
                push_u32(&mut body, id);
                push_vec3(&mut body, *pos);
            }
            SessionOp::SetVelocity { entity, vel } => {
                body.push(OP_SET_VELOCITY);
                let id = strings.intern(entity)?;
                push_u32(&mut body, id);
                push_vec3(&mut body, *vel);
            }
            SessionOp::ApplyImpulse { entity, impulse } => {
                body.push(OP_APPLY_IMPULSE);
                let id = strings.intern(entity)?;
                push_u32(&mut body, id);
                push_vec3(&mut body, *impulse);
            }
            SessionOp::SpawnEntity(spec) => {
                body.push(OP_SPAWN_ENTITY);
                encode_spawn_spec(&mut body, &mut strings, spec)?;
            }
            SessionOp::DespawnEntity(entity) => {
                body.push(OP_DESPAWN_ENTITY);
                let id = strings.intern(entity)?;
                push_u32(&mut body, id);
            }
            SessionOp::ReloadScripts(index) => {
                body.push(OP_RELOAD_SCRIPTS);
                let idx = u64::try_from(*index)
                    .map_err(|_| anyhow::anyhow!("reload index exceeds u64"))?;
                push_u64(&mut body, idx);
            }
        }
    }

    let mut out = Vec::with_capacity(ARCHIVE_HEADER_LEN + body.len() + 128);
    out.resize(ARCHIVE_HEADER_LEN, 0);
    push_len(&mut out, ops.len())?;
    push_len(&mut out, strings.strings.len())?;
    for s in &strings.strings {
        push_len(&mut out, s.len())?;
        out.extend_from_slice(s.as_bytes());
    }
    push_len(&mut out, inputs.entries.len())?;
    for (keys, axes) in &inputs.entries {
        push_len(&mut out, keys.len())?;
        for &key_id in keys {
            push_u32(&mut out, key_id);
        }
        push_len(&mut out, axes.len())?;
        for &(axis_id, bits) in axes {
            push_u32(&mut out, axis_id);
            push_u32(&mut out, bits);
        }
    }
    out.extend_from_slice(&body);
    let payload_len = u32::try_from(out.len() - ARCHIVE_HEADER_LEN)
        .context("rollback archive chunk exceeds u32")?;
    let checksum = digest(&SHA256, &out[ARCHIVE_HEADER_LEN..]);
    out[..4].copy_from_slice(&ARCHIVE_MAGIC);
    out[4..8].copy_from_slice(&payload_len.to_le_bytes());
    out[8..ARCHIVE_HEADER_LEN].copy_from_slice(checksum.as_ref());
    Ok(out)
}

struct ChunkReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ChunkReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|&e| e <= self.data.len())
            .ok_or_else(|| anyhow::anyhow!("truncated rollback history"))?;
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => anyhow::bail!("corrupt rollback history: invalid boolean"),
        }
    }

    fn read_u32(&mut self) -> Result<u32> {
        let bytes: [u8; 4] = self.read_bytes(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(bytes))
    }

    fn read_u64(&mut self) -> Result<u64> {
        let bytes: [u8; 8] = self.read_bytes(8)?.try_into().unwrap();
        Ok(u64::from_le_bytes(bytes))
    }

    fn read_f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    fn read_vec3(&mut self) -> Result<[f32; 3]> {
        Ok([self.read_f32()?, self.read_f32()?, self.read_f32()?])
    }

    fn read_vec4(&mut self) -> Result<[f32; 4]> {
        Ok([
            self.read_f32()?,
            self.read_f32()?,
            self.read_f32()?,
            self.read_f32()?,
        ])
    }

    fn read_count(&mut self, min_entry_bytes: usize) -> Result<usize> {
        let count = usize::try_from(self.read_u32()?)
            .map_err(|_| anyhow::anyhow!("corrupt rollback history: count exceeds usize"))?;
        ensure!(
            count <= self.remaining() / min_entry_bytes,
            "truncated rollback history"
        );
        Ok(count)
    }

    fn read_str(&mut self) -> Result<&'a str> {
        let len = usize::try_from(self.read_u32()?).map_err(|_| {
            anyhow::anyhow!("corrupt rollback history: string length exceeds usize")
        })?;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .map_err(|_| anyhow::anyhow!("corrupt rollback history: invalid utf-8"))
    }

    fn read_interned<'s>(&mut self, strings: &[&'s str]) -> Result<&'s str> {
        let id = usize::try_from(self.read_u32()?)
            .map_err(|_| anyhow::anyhow!("corrupt rollback history: string index exceeds usize"))?;
        strings
            .get(id)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("corrupt rollback history: string index out of range"))
    }

    fn read_opt_interned(&mut self, strings: &[&str]) -> Result<Option<String>> {
        if self.read_bool()? {
            Ok(Some(self.read_interned(strings)?.to_owned()))
        } else {
            Ok(None)
        }
    }

    fn read_opt_f32(&mut self) -> Result<Option<f32>> {
        if self.read_bool()? {
            Ok(Some(self.read_f32()?))
        } else {
            Ok(None)
        }
    }

    fn read_opt_vec3(&mut self) -> Result<Option<[f32; 3]>> {
        if self.read_bool()? {
            Ok(Some(self.read_vec3()?))
        } else {
            Ok(None)
        }
    }
}

fn decode_spawn_spec(reader: &mut ChunkReader<'_>, strings: &[&str]) -> Result<SpawnEntitySpec> {
    let mesh_source = reader.read_opt_interned(strings)?;
    let name = reader.read_interned(strings)?.to_owned();
    let tag_count = reader.read_count(4)?;
    let mut tags = Vec::with_capacity(tag_count);
    for _ in 0..tag_count {
        tags.push(reader.read_interned(strings)?.to_owned());
    }
    let position = reader.read_vec3()?;
    let rotation_deg = reader.read_vec3()?;
    let body_type = reader.read_opt_interned(strings)?;
    let mass = reader.read_f32()?;
    let friction = reader.read_f32()?;
    let restitution = reader.read_f32()?;
    let fixed_rotation = reader.read_bool()?;
    let ccd = reader.read_bool()?;
    let shape = reader.read_opt_interned(strings)?;
    let half_extents = reader.read_opt_vec3()?;
    let radius = reader.read_opt_f32()?;
    let half_height = reader.read_opt_f32()?;
    let layer = reader.read_u32()?;
    let mask = reader.read_u32()?;
    let color = reader.read_vec4()?;
    let linear_velocity = reader.read_vec3()?;
    let parent = reader.read_opt_interned(strings)?;
    let parent_bone = reader.read_opt_interned(strings)?;
    Ok(SpawnEntitySpec {
        mesh_source,
        name,
        tags,
        position,
        rotation_deg,
        body_type,
        mass,
        friction,
        restitution,
        fixed_rotation,
        ccd,
        shape,
        half_extents,
        radius,
        half_height,
        layer,
        mask,
        color,
        linear_velocity,
        parent,
        parent_bone,
    })
}

fn decode_chunk(
    payload: &[u8],
    expected_ops: usize,
    mut apply: impl FnMut(ReplayedOp<'_>) -> Result<()>,
) -> Result<()> {
    let mut reader = ChunkReader::new(payload);
    let op_count = usize::try_from(reader.read_u32()?)
        .map_err(|_| anyhow::anyhow!("corrupt rollback history: op count exceeds usize"))?;
    ensure!(op_count == expected_ops, "incomplete rollback history");

    let string_count = reader.read_count(4)?;
    let mut strings = Vec::with_capacity(string_count);
    for _ in 0..string_count {
        strings.push(reader.read_str()?);
    }

    let input_count = reader.read_count(8)?;
    ensure!(input_count <= op_count, "excess rollback input entries");
    let mut inputs = Vec::with_capacity(input_count);
    for _ in 0..input_count {
        let key_count = reader.read_count(4)?;
        let mut keys = BTreeSet::new();
        for _ in 0..key_count {
            keys.insert(reader.read_interned(&strings)?.to_owned());
        }
        let axis_count = reader.read_count(8)?;
        let mut axes = BTreeMap::new();
        for _ in 0..axis_count {
            let name = reader.read_interned(&strings)?.to_owned();
            let val = reader.read_f32()?;
            axes.insert(name, val);
        }
        inputs.push((keys, axes));
    }

    for _ in 0..op_count {
        let op = match reader.read_u8()? {
            OP_STEP_TICKS => ReplayedOp::StepTicks(reader.read_u64()?),
            OP_STEP_WITH_INPUT => {
                let ticks = reader.read_u64()?;
                let input_id = usize::try_from(reader.read_u32()?).map_err(|_| {
                    anyhow::anyhow!("corrupt rollback history: input index exceeds usize")
                })?;
                let (keys, axes) = inputs.get(input_id).ok_or_else(|| {
                    anyhow::anyhow!("corrupt rollback history: input index out of range")
                })?;
                ReplayedOp::StepWithInput { ticks, keys, axes }
            }
            OP_SET_POSITION => ReplayedOp::SetPosition {
                entity: reader.read_interned(&strings)?,
                pos: reader.read_vec3()?,
            },
            OP_SET_VELOCITY => ReplayedOp::SetVelocity {
                entity: reader.read_interned(&strings)?,
                vel: reader.read_vec3()?,
            },
            OP_APPLY_IMPULSE => ReplayedOp::ApplyImpulse {
                entity: reader.read_interned(&strings)?,
                impulse: reader.read_vec3()?,
            },
            OP_SPAWN_ENTITY => {
                let spec = decode_spawn_spec(&mut reader, &strings)?;
                ReplayedOp::SpawnEntity(SpawnRef::Owned(Box::new(spec)))
            }
            OP_DESPAWN_ENTITY => ReplayedOp::DespawnEntity(reader.read_interned(&strings)?),
            OP_RELOAD_SCRIPTS => {
                let index = usize::try_from(reader.read_u64()?).map_err(|_| {
                    anyhow::anyhow!("corrupt rollback history: reload index exceeds usize")
                })?;
                ReplayedOp::ReloadScripts(index)
            }
            _ => anyhow::bail!("corrupt rollback history: unknown operation tag"),
        };
        apply(op)?;
    }

    ensure!(
        reader.remaining() == 0,
        "corrupt rollback history: trailing chunk bytes"
    );
    Ok(())
}

#[derive(Default)]
pub(super) struct ArchivedOps {
    pub(super) file: Option<std::fs::File>,
    pub(super) bytes: u64,
    largest_payload: usize,
}

impl ArchivedOps {
    // Spill only committed operations, before touching the next command. A partial
    // write leaves the previous byte boundary and the entire in-memory tail intact.
    pub(super) fn make_room(&mut self, recent: &mut Vec<SessionOp>) -> Result<()> {
        if recent.len() < RECENT_OPS {
            return Ok(());
        }
        let encoded = encode_chunk(recent)?;
        let next_bytes = self
            .bytes
            .checked_add(encoded.len() as u64)
            .ok_or_else(|| anyhow::anyhow!("rollback archive size overflow"))?;
        if self.file.is_none() {
            self.file = Some(tempfile::tempfile()?);
        }
        let file = self.file.as_mut().unwrap();
        file.seek(SeekFrom::Start(self.bytes))?;
        file.write_all(&encoded)?;
        self.largest_payload = self.largest_payload.max(encoded.len() - ARCHIVE_HEADER_LEN);
        self.bytes = next_bytes;
        recent.clear();
        Ok(())
    }

    pub(super) fn replay(
        &mut self,
        mut apply: impl FnMut(ReplayedOp<'_>) -> Result<()>,
    ) -> Result<()> {
        if self.bytes == 0 {
            return Ok(());
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing rollback history"))?;
        file.rewind()?;
        let mut remaining = self.bytes;
        let mut buf = Vec::new();
        while remaining > 0 {
            ensure!(
                remaining >= ARCHIVE_HEADER_LEN as u64,
                "truncated rollback history"
            );
            let mut header = [0u8; ARCHIVE_HEADER_LEN];
            file.read_exact(&mut header)
                .map_err(|_| anyhow::anyhow!("truncated rollback history"))?;
            ensure!(
                header[0..4] == ARCHIVE_MAGIC,
                "corrupt rollback history: bad magic"
            );
            let payload_len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as u64;
            ensure!(payload_len > 0, "corrupt rollback history: empty chunk");
            remaining -= ARCHIVE_HEADER_LEN as u64;
            ensure!(payload_len <= remaining, "truncated rollback history");
            remaining -= payload_len;

            // A damaged tick count could otherwise trigger a very long replay.
            // Limit allocations using the largest chunk actually written by this session.
            ensure!(
                payload_len <= self.largest_payload as u64,
                "invalid rollback chunk size"
            );
            buf.resize(payload_len as usize, 0);
            file.read_exact(&mut buf)
                .context("truncated rollback history")?;
            ensure!(
                digest(&SHA256, &buf).as_ref() == &header[8..],
                "rollback checksum mismatch"
            );
            decode_chunk(&buf, RECENT_OPS, &mut apply)?;
        }
        Ok(())
    }
}
