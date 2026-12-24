//! Bounded, tick-driven RFC 6455 transport. No socket operation blocks.
use crate::{MAX_BYTES, MAX_READS};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
};

const MAX_CONNECTIONS: usize = 64;
const MAX_HTTP: usize = 4096;
const MAX_QUEUE: usize = 65536;

type Messages = Vec<(u64, Vec<u8>)>;

pub(crate) struct Transport {
    listener: TcpListener,
    next: u64,
    connections: BTreeMap<u64, Connection>,
}
struct Connection {
    stream: TcpStream,
    input: Vec<u8>,
    output: Vec<u8>,
    written: usize,
    upgraded: bool,
    closing: bool,
    last_message: u64,
    fragment: Option<(u8, Vec<u8>)>,
}
impl Transport {
    pub(crate) fn bind(addr: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            next: 0,
            connections: BTreeMap::new(),
        })
    }
    pub(crate) fn address(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
    pub(crate) fn poll(&mut self, tick: u64) -> io::Result<(Messages, Vec<u64>)> {
        for _ in 0..MAX_READS {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if self.connections.len() >= MAX_CONNECTIONS {
                        continue;
                    }
                    stream.set_nonblocking(true)?;
                    stream.set_nodelay(true)?;
                    self.next += 1;
                    self.connections.insert(
                        self.next,
                        Connection {
                            stream,
                            input: Vec::new(),
                            output: Vec::new(),
                            written: 0,
                            upgraded: false,
                            closing: false,
                            last_message: tick,
                            fragment: None,
                        },
                    );
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        let mut messages = Vec::new();
        let mut closed = Vec::new();
        self.connections.retain(|&id, c| {
            let result = c.poll(tick, id, &mut messages);
            if result.is_err() || (c.closing && c.written == c.output.len()) {
                closed.push(id);
                false
            } else {
                true
            }
        });
        Ok((messages, closed))
    }
    pub(crate) fn send(&mut self, id: u64, bytes: &[u8], binary: bool) {
        if let Some(c) = self.connections.get_mut(&id)
            && c.upgraded
            && !c.closing
            && c.queue(if binary { 2 } else { 1 }, bytes)
                .and_then(|()| c.flush())
                .is_err()
        {
            c.closing = true;
        }
    }
}
fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "Invalid WebSocket message")
}
impl Connection {
    fn flush(&mut self) -> io::Result<()> {
        while self.written < self.output.len() {
            match self.stream.write(&self.output[self.written..]) {
                Ok(0) => return Err(invalid()),
                Ok(n) => self.written += n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        self.output.clear();
        self.written = 0;
        Ok(())
    }
    fn queue(&mut self, opcode: u8, bytes: &[u8]) -> io::Result<()> {
        if self.output.len() - self.written + bytes.len() + 4 > MAX_QUEUE {
            return Err(invalid());
        }
        if self.written > 0 {
            self.output.drain(..self.written);
            self.written = 0;
        }
        self.output.push(0x80 | opcode);
        if bytes.len() < 126 {
            self.output.push(bytes.len() as u8);
        } else {
            self.output.push(126);
            self.output
                .extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        self.output.extend_from_slice(bytes);
        Ok(())
    }
    fn poll(&mut self, tick: u64, id: u64, messages: &mut Vec<(u64, Vec<u8>)>) -> io::Result<()> {
        if tick.saturating_sub(self.last_message) >= crate::TIMEOUT_TICKS {
            return Err(invalid());
        }
        self.flush()?;
        if self.closing {
            return Ok(());
        }
        let mut buf = [0; MAX_HTTP];
        let mut eof = false;
        // Keep both work and buffered bytes bounded, including pipelined frames.
        for _ in 0..4 {
            match self.stream.read(&mut buf) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => {
                    self.input.extend_from_slice(&buf[..n]);
                    if self.input.len() > MAX_QUEUE {
                        return Err(invalid());
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        if !self.upgraded {
            if let Some(end) = self.input.windows(4).position(|w| w == b"\r\n\r\n") {
                if end + 4 > MAX_HTTP {
                    return Err(invalid());
                }
                let accept = handshake(&self.input[..end + 4])?;
                self.output.extend_from_slice(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes());
                self.input.drain(..end + 4);
                self.upgraded = true;
                self.last_message = tick;
            } else {
                if eof || self.input.len() >= MAX_HTTP {
                    return Err(invalid());
                }
                return Ok(());
            }
        }
        let previous_count = messages.len();
        for _ in 0..MAX_READS {
            if messages.len() >= MAX_READS {
                break;
            }
            if self.input.len() < 2 {
                break;
            }
            let a = self.input[0];
            let b = self.input[1];
            let opcode = a & 15;
            let fin = a & 128 != 0;
            if a & 112 != 0 || b & 128 == 0 {
                return Err(invalid());
            }
            let mut offset = 2;
            let len = match b & 127 {
                126 => {
                    if self.input.len() < 4 {
                        break;
                    }
                    offset = 4;
                    let n = u16::from_be_bytes([self.input[2], self.input[3]]) as usize;
                    if n < 126 {
                        return Err(invalid());
                    }
                    n
                }
                127 => return Err(invalid()), // All valid payloads fit in u16.
                n => n as usize,
            };
            if len > MAX_BYTES || (opcode >= 8 && (!fin || len > 125)) {
                return Err(invalid());
            }
            if self.input.len() < offset + 4 + len {
                break;
            }
            let mask = &self.input[offset..offset + 4];
            let payload: Vec<u8> = self.input[offset + 4..offset + 4 + len]
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ mask[i % 4])
                .collect();
            self.input.drain(..offset + 4 + len);
            match opcode {
                0 => {
                    let (kind, mut bytes) = self.fragment.take().ok_or_else(invalid)?;
                    bytes.extend_from_slice(&payload);
                    if bytes.len() > MAX_BYTES {
                        return Err(invalid());
                    }
                    if fin {
                        if kind == 1 {
                            std::str::from_utf8(&bytes).map_err(|_| invalid())?;
                        }
                        messages.push((id, bytes));
                    } else {
                        self.fragment = Some((kind, bytes));
                    }
                }
                1 | 2 => {
                    if self.fragment.is_some() {
                        return Err(invalid());
                    }
                    if fin {
                        if opcode == 1 {
                            std::str::from_utf8(&payload).map_err(|_| invalid())?;
                        }
                        messages.push((id, payload));
                    } else {
                        self.fragment = Some((opcode, payload));
                    }
                }
                8 => {
                    if payload.len() == 1 {
                        return Err(invalid());
                    }
                    if payload.len() >= 2 {
                        let code = u16::from_be_bytes([payload[0], payload[1]]);
                        if !(1000..=4999).contains(&code)
                            || [1004, 1005, 1006, 1015].contains(&code)
                            || (1016..3000).contains(&code)
                        {
                            return Err(invalid());
                        }
                        std::str::from_utf8(&payload[2..]).map_err(|_| invalid())?;
                    }
                    self.queue(8, &payload)?;
                    self.closing = true;
                    break;
                }
                9 => self.queue(10, &payload)?,
                10 => {}
                _ => return Err(invalid()),
            }
        }
        if messages.len() > previous_count {
            self.last_message = tick;
        }
        self.flush()?;
        if eof {
            return Err(invalid());
        }
        Ok(())
    }
}

fn handshake(bytes: &[u8]) -> io::Result<String> {
    let request = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let mut lines = request.split("\r\n");
    let first: Vec<_> = lines
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    if first.len() != 3 || first[0] != "GET" || first[2] != "HTTP/1.1" {
        return Err(invalid());
    }
    let mut key = None;
    let mut upgrade = false;
    let mut connection = false;
    let mut version = false;
    for line in lines.filter(|s| !s.is_empty()) {
        let (name, value) = line.split_once(':').ok_or_else(invalid)?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "sec-websocket-key" => {
                if key.is_some() {
                    return Err(invalid());
                }
                key = Some(value);
            }
            "upgrade" => upgrade = value.eq_ignore_ascii_case("websocket"),
            "connection" => {
                connection = value
                    .split(',')
                    .any(|s| s.trim().eq_ignore_ascii_case("upgrade"))
            }
            "sec-websocket-version" => version = value == "13",
            _ => {}
        }
    }
    let key = key.ok_or_else(invalid)?;
    if !upgrade
        || !connection
        || !version
        || key.len() != 24
        || !key.ends_with("==")
        || !key[..22]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
        || !b"AQgw".contains(&key.as_bytes()[21])
    {
        return Err(invalid());
    }
    Ok(base64(&sha1(
        format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
    )))
}
// SHA-1 is required only for RFC 6455's public upgrade challenge.
fn sha1(bytes: &[u8]) -> [u8; 20] {
    let mut data = bytes.to_vec();
    let bits = (data.len() as u64) * 8;
    data.push(128);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bits.to_be_bytes());
    let mut h = [
        0x67452301u32,
        0xefcdab89,
        0x98badcfe,
        0x10325476,
        0xc3d2e1f0,
    ];
    for block in data.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, bytes) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*bytes);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (value, add) in h.iter_mut().zip([a, b, c, d, e]) {
            *value = value.wrapping_add(add);
        }
    }
    let mut out = [0; 20];
    for (bytes, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        bytes.copy_from_slice(&value.to_be_bytes());
    }
    out
}
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for b in bytes.chunks(3) {
        let n = (u32::from(b[0]) << 16)
            | (u32::from(*b.get(1).unwrap_or(&0)) << 8)
            | u32::from(*b.get(2).unwrap_or(&0));
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if b.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if b.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
