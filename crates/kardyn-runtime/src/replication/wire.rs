//! Compact lossless wire codec for [`SceneFrame`] and [`Pose`].
//!
//! Outer serde layout (version 2):
//! `(2u8, scene, tick, names, packed_poses)`
//!
//! Human-readable formats (such as JSON) encode `packed_poses` as unpadded
//! URL-safe Base64 (RFC 4648). Binary formats encode raw bytes directly.
//! All floats are little-endian IEEE 754 `f32`, with exact bit checks for
//! common zero/identity/unit/axis-aligned cases so round-trips are bit-exact.

use super::{Pose, SceneFrame};
use glam::{Quat, Vec3};
use kardyn_core::PhysicsMode;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, Visitor},
    ser::{self, SerializeSeq},
};
use std::fmt;

pub(super) const WIRE_VERSION: u8 = 2;

const HEADER_MODE_3D: u8 = 0x01;

const FLAG_PRESENT: u8 = 0x01;
const POS_SHIFT: u8 = 1;
const ROT_SHIFT: u8 = 3;
const SCALE_SHIFT: u8 = 5;
const FLAG_GEN_ONE: u8 = 0x80;

const POS_ZERO: u8 = 0;
const POS_XY: u8 = 1;
const POS_XYZ: u8 = 2;
const POS_XZ: u8 = 3;

const ROT_IDENTITY: u8 = 0;
const ROT_Z: u8 = 1;
const ROT_Y: u8 = 2;
const ROT_XYZW: u8 = 3;

const SCALE_ONE: u8 = 0;
const SCALE_UNIFORM: u8 = 1;
const SCALE_XY: u8 = 2;
const SCALE_XYZ: u8 = 3;

const ZERO_BITS: u32 = 0.0_f32.to_bits();
const ONE_BITS: u32 = 1.0_f32.to_bits();

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

struct EntityNames<'a>(&'a [(String, Option<Pose>)]);

impl Serialize for EntityNames<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for (name, _) in self.0 {
            seq.serialize_element(name)?;
        }
        seq.end()
    }
}

struct PackedBytes<'a>(&'a [u8]);

impl Serialize for PackedBytes<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.serialize_str(&base64_encode(self.0))
        } else {
            serializer.serialize_bytes(self.0)
        }
    }
}

struct OwnedPackedBytes(Vec<u8>);

impl<'de> Deserialize<'de> for OwnedPackedBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Base64Visitor;

        impl Visitor<'_> for Base64Visitor {
            type Value = OwnedPackedBytes;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("base64-encoded pose payload")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                base64_decode(value)
                    .map(OwnedPackedBytes)
                    .map_err(E::custom)
            }
        }

        struct BytesVisitor;

        impl Visitor<'_> for BytesVisitor {
            type Value = OwnedPackedBytes;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("packed pose bytes")
            }

            fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<Self::Value, E> {
                Ok(OwnedPackedBytes(value.to_vec()))
            }

            fn visit_byte_buf<E: de::Error>(self, value: Vec<u8>) -> Result<Self::Value, E> {
                Ok(OwnedPackedBytes(value))
            }
        }

        if deserializer.is_human_readable() {
            deserializer.deserialize_str(Base64Visitor)
        } else {
            deserializer.deserialize_byte_buf(BytesVisitor)
        }
    }
}

pub(super) fn serialize_frame<S: Serializer>(
    frame: &SceneFrame,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let packed = encode_payload(frame).map_err(ser::Error::custom)?;
    (
        WIRE_VERSION,
        frame.scene.as_str(),
        frame.tick,
        EntityNames(&frame.entities),
        PackedBytes(&packed),
    )
        .serialize(serializer)
}

pub(super) fn deserialize_frame<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<SceneFrame, D::Error> {
    let (version, scene, tick, names, OwnedPackedBytes(packed)): (
        u8,
        String,
        u64,
        Vec<String>,
        OwnedPackedBytes,
    ) = Deserialize::deserialize(deserializer)?;
    if version != WIRE_VERSION {
        return Err(de::Error::custom("unsupported SceneFrame wire version"));
    }
    let frame = decode_payload(scene, tick, names, &packed).map_err(de::Error::custom)?;
    if !frame.valid() {
        return Err(de::Error::custom("invalid SceneFrame"));
    }
    Ok(frame)
}

fn encode_payload(frame: &SceneFrame) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity(5 + frame.entities.len() * 20);
    let header_flags = match frame.mode {
        PhysicsMode::Mode2D => 0,
        PhysicsMode::Mode3D => HEADER_MODE_3D,
    };
    out.push(header_flags);
    write_f32(&mut out, frame.fixed_dt)?;

    for (_, pose) in &frame.entities {
        let Some(pose) = pose else {
            out.push(0);
            continue;
        };
        encode_pose(&mut out, pose)?;
    }
    Ok(out)
}

fn encode_pose(out: &mut Vec<u8>, pose: &Pose) -> Result<(), &'static str> {
    let p = pose.position;
    let r = pose.rotation;
    let s = pose.scale;

    let pos_kind =
        if p.x.to_bits() == ZERO_BITS && p.y.to_bits() == ZERO_BITS && p.z.to_bits() == ZERO_BITS {
            POS_ZERO
        } else if p.z.to_bits() == ZERO_BITS {
            POS_XY
        } else if p.y.to_bits() == ZERO_BITS {
            POS_XZ
        } else {
            POS_XYZ
        };

    let rot_kind = if r.x.to_bits() == ZERO_BITS
        && r.y.to_bits() == ZERO_BITS
        && r.z.to_bits() == ZERO_BITS
        && r.w.to_bits() == ONE_BITS
    {
        ROT_IDENTITY
    } else if r.x.to_bits() == ZERO_BITS && r.y.to_bits() == ZERO_BITS {
        ROT_Z
    } else if r.x.to_bits() == ZERO_BITS && r.z.to_bits() == ZERO_BITS {
        ROT_Y
    } else {
        ROT_XYZW
    };

    let scale_kind =
        if s.x.to_bits() == ONE_BITS && s.y.to_bits() == ONE_BITS && s.z.to_bits() == ONE_BITS {
            SCALE_ONE
        } else if s.x.to_bits() == s.y.to_bits() && s.y.to_bits() == s.z.to_bits() {
            SCALE_UNIFORM
        } else if s.z.to_bits() == ONE_BITS {
            SCALE_XY
        } else {
            SCALE_XYZ
        };

    let idx = pose.id as u32;
    let generation = (pose.id >> 32) as u32;
    let mut flags = FLAG_PRESENT
        | (pos_kind << POS_SHIFT)
        | (rot_kind << ROT_SHIFT)
        | (scale_kind << SCALE_SHIFT);
    if generation == 1 {
        flags |= FLAG_GEN_ONE;
    }
    out.push(flags);

    write_varint_u32(out, idx);
    if generation != 1 {
        write_varint_u32(out, generation);
    }

    match pos_kind {
        POS_ZERO => {}
        POS_XY => {
            write_f32(out, p.x)?;
            write_f32(out, p.y)?;
        }
        POS_XZ => {
            write_f32(out, p.x)?;
            write_f32(out, p.z)?;
        }
        POS_XYZ => {
            write_f32(out, p.x)?;
            write_f32(out, p.y)?;
            write_f32(out, p.z)?;
        }
        _ => unreachable!(),
    }

    match rot_kind {
        ROT_IDENTITY => {}
        ROT_Z => {
            write_f32(out, r.z)?;
            write_f32(out, r.w)?;
        }
        ROT_Y => {
            write_f32(out, r.y)?;
            write_f32(out, r.w)?;
        }
        ROT_XYZW => {
            write_f32(out, r.x)?;
            write_f32(out, r.y)?;
            write_f32(out, r.z)?;
            write_f32(out, r.w)?;
        }
        _ => unreachable!(),
    }

    match scale_kind {
        SCALE_ONE => {}
        SCALE_UNIFORM => {
            write_f32(out, s.x)?;
        }
        SCALE_XY => {
            write_f32(out, s.x)?;
            write_f32(out, s.y)?;
        }
        SCALE_XYZ => {
            write_f32(out, s.x)?;
            write_f32(out, s.y)?;
            write_f32(out, s.z)?;
        }
        _ => unreachable!(),
    }

    Ok(())
}

fn decode_payload(
    scene: String,
    tick: u64,
    names: Vec<String>,
    bytes: &[u8],
) -> Result<SceneFrame, &'static str> {
    let mut reader = Reader(bytes);
    let header_flags = reader.read_u8()?;
    if header_flags & !HEADER_MODE_3D != 0 {
        return Err("invalid SceneFrame header flags");
    }
    let mode = if header_flags & HEADER_MODE_3D != 0 {
        PhysicsMode::Mode3D
    } else {
        PhysicsMode::Mode2D
    };
    let fixed_dt = reader.read_f32()?;

    let mut entities = Vec::with_capacity(names.len());
    for name in names {
        let pose = decode_pose(&mut reader)?;
        entities.push((name, pose));
    }

    if !reader.is_empty() {
        return Err("trailing bytes in packed pose payload");
    }

    Ok(SceneFrame {
        scene,
        mode,
        fixed_dt,
        tick,
        entities,
    })
}

fn decode_pose(reader: &mut Reader<'_>) -> Result<Option<Pose>, &'static str> {
    let flags = reader.read_u8()?;
    if flags & FLAG_PRESENT == 0 {
        if flags != 0 {
            return Err("invalid absent pose flags");
        }
        return Ok(None);
    }

    let idx = reader.read_varint_u32()?;
    let generation = if flags & FLAG_GEN_ONE != 0 {
        1
    } else {
        let g = reader.read_varint_u32()?;
        if g == 1 {
            return Err("non-canonical entity generation encoding");
        }
        g
    };
    let id = (u64::from(generation) << 32) | u64::from(idx);

    let pos_kind = (flags >> POS_SHIFT) & 0x03;
    let position = match pos_kind {
        POS_ZERO => Vec3::ZERO,
        POS_XY => Vec3::new(reader.read_f32()?, reader.read_f32()?, 0.0),
        POS_XYZ => Vec3::new(reader.read_f32()?, reader.read_f32()?, reader.read_f32()?),
        POS_XZ => Vec3::new(reader.read_f32()?, 0.0, reader.read_f32()?),
        _ => unreachable!(),
    };

    let rot_kind = (flags >> ROT_SHIFT) & 0x03;
    let rotation = match rot_kind {
        ROT_IDENTITY => Quat::IDENTITY,
        ROT_Z => Quat::from_xyzw(0.0, 0.0, reader.read_f32()?, reader.read_f32()?),
        ROT_Y => Quat::from_xyzw(0.0, reader.read_f32()?, 0.0, reader.read_f32()?),
        ROT_XYZW => Quat::from_xyzw(
            reader.read_f32()?,
            reader.read_f32()?,
            reader.read_f32()?,
            reader.read_f32()?,
        ),
        _ => unreachable!(),
    };

    let scale_kind = (flags >> SCALE_SHIFT) & 0x03;
    let scale = match scale_kind {
        SCALE_ONE => Vec3::ONE,
        SCALE_UNIFORM => Vec3::splat(reader.read_f32()?),
        SCALE_XY => Vec3::new(reader.read_f32()?, reader.read_f32()?, 1.0),
        SCALE_XYZ => Vec3::new(reader.read_f32()?, reader.read_f32()?, reader.read_f32()?),
        _ => unreachable!(),
    };

    Ok(Some(Pose {
        id,
        position,
        rotation,
        scale,
    }))
}

fn write_f32(out: &mut Vec<u8>, value: f32) -> Result<(), &'static str> {
    if !value.is_finite() {
        return Err("non-finite float in SceneFrame");
    }
    out.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

fn write_varint_u32(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn read_u8(&mut self) -> Result<u8, &'static str> {
        let (&first, rest) = self
            .0
            .split_first()
            .ok_or("unexpected end of pose payload")?;
        self.0 = rest;
        Ok(first)
    }

    fn read_f32(&mut self) -> Result<f32, &'static str> {
        if self.0.len() < 4 {
            return Err("unexpected end of pose payload");
        }
        let (head, rest) = self.0.split_at(4);
        self.0 = rest;
        let value = f32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        if !value.is_finite() {
            return Err("non-finite float in pose payload");
        }
        Ok(value)
    }

    fn read_varint_u32(&mut self) -> Result<u32, &'static str> {
        let mut value = 0u32;
        let mut shift = 0u32;
        loop {
            let byte = self.read_u8()?;
            if shift == 28 && byte >= 0x10 {
                return Err("varint overflow");
            }
            if shift > 0 && byte == 0 {
                return Err("non-canonical varint");
            }
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
    }
}

pub(super) fn base64_encode(input: &[u8]) -> String {
    let encoded_len = (input.len() / 3) * 4
        + match input.len() % 3 {
            0 => 0,
            1 => 2,
            _ => 3,
        };
    let mut out = Vec::with_capacity(encoded_len);
    let (chunks, rem) = input.as_chunks::<3>();
    for &[a, b, c] in chunks {
        let n = (u32::from(a) << 16) | (u32::from(b) << 8) | u32::from(c);
        out.push(B64_ALPHABET[((n >> 18) & 0x3f) as usize]);
        out.push(B64_ALPHABET[((n >> 12) & 0x3f) as usize]);
        out.push(B64_ALPHABET[((n >> 6) & 0x3f) as usize]);
        out.push(B64_ALPHABET[(n & 0x3f) as usize]);
    }
    match rem {
        [] => {}
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(B64_ALPHABET[((n >> 18) & 0x3f) as usize]);
            out.push(B64_ALPHABET[((n >> 12) & 0x3f) as usize]);
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(B64_ALPHABET[((n >> 18) & 0x3f) as usize]);
            out.push(B64_ALPHABET[((n >> 12) & 0x3f) as usize]);
            out.push(B64_ALPHABET[((n >> 6) & 0x3f) as usize]);
        }
        _ => unreachable!(),
    }
    String::from_utf8(out).expect("base64 alphabet is valid UTF-8")
}

pub(super) fn base64_decode(input: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = input.as_bytes();
    if bytes.len() % 4 == 1 {
        return Err("invalid base64 length");
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3 + (bytes.len() % 4).saturating_sub(1));
    let (chunks, rem) = bytes.as_chunks::<4>();
    for &[c0, c1, c2, c3] in chunks {
        let a = u32::from(decode_sextet(c0)?);
        let b = u32::from(decode_sextet(c1)?);
        let c = u32::from(decode_sextet(c2)?);
        let d = u32::from(decode_sextet(c3)?);
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
        out.push(n as u8);
    }
    match rem {
        [] => {}
        [c0, c1] => {
            let a = decode_sextet(*c0)?;
            let b = decode_sextet(*c1)?;
            if b & 0x0f != 0 {
                return Err("non-canonical base64 trailing bits");
            }
            out.push((a << 2) | (b >> 4));
        }
        [c0, c1, c2] => {
            let a = decode_sextet(*c0)?;
            let b = decode_sextet(*c1)?;
            let c = decode_sextet(*c2)?;
            if c & 0x03 != 0 {
                return Err("non-canonical base64 trailing bits");
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        }
        _ => unreachable!(),
    }
    Ok(out)
}

fn decode_sextet(byte: u8) -> Result<u8, &'static str> {
    match byte {
        b'A'..=b'Z' => Ok(byte - b'A'),
        b'a'..=b'z' => Ok(byte - b'a' + 26),
        b'0'..=b'9' => Ok(byte - b'0' + 52),
        b'-' => Ok(62),
        b'_' => Ok(63),
        _ => Err("invalid base64 character"),
    }
}
