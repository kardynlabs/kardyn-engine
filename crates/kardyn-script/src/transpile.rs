//! Fast in-process TypeScript-to-JavaScript transpilation via SWC.

use crate::ScriptError;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use swc_common::SourceMap;
use swc_common::errors::{EmitterWriter, Handler};
use swc_common::sync::Lrc;
use swc_ts_fast_strip::{Mode, Options};

const MAX_TRANSPILE_CACHE_ENTRIES: usize = 128;

type TranspileCacheMap = HashMap<u64, (String, String, String)>;

fn transpile_cache() -> &'static Mutex<TranspileCacheMap> {
    static CACHE: OnceLock<Mutex<TranspileCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(filename: &str, source: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in filename.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= 0xff;
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    for &b in source.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Transpile TypeScript source into JavaScript ready for QuickJS-ng.
pub fn transpile_typescript(filename: &str, source: &str) -> Result<String, ScriptError> {
    let key = cache_key(filename, source);
    if let Ok(guard) = transpile_cache().lock()
        && let Some((cached_name, cached_src, cached_js)) = guard.get(&key)
        && cached_name == filename
        && cached_src == source
    {
        return Ok(cached_js.clone());
    }

    let cm: Lrc<SourceMap> = Default::default();
    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    struct SharedWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for SharedWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let emitter = Box::new(EmitterWriter::new(
        Box::new(SharedWriter(buf.clone())),
        Some(cm.clone()),
        false,
        false,
    ));
    let handler = Handler::with_emitter(true, false, emitter);

    let options = Options {
        filename: Some(filename.to_string()),
        mode: Mode::Transform,
        ..Default::default()
    };

    let globals = swc_common::Globals::new();
    match swc_common::GLOBALS.set(&globals, || {
        swc_ts_fast_strip::operate(&cm, &handler, source.to_string(), options)
    }) {
        Ok(out) => {
            if let Ok(mut guard) = transpile_cache().lock() {
                if guard.len() >= MAX_TRANSPILE_CACHE_ENTRIES {
                    guard.clear();
                }
                guard.insert(
                    key,
                    (filename.to_string(), source.to_string(), out.code.clone()),
                );
            }
            Ok(out.code)
        }
        Err(err) => {
            let details = String::from_utf8_lossy(&buf.lock().unwrap())
                .trim()
                .to_string();
            if details.is_empty() {
                Err(ScriptError::Transpile(err.to_string()))
            } else {
                Err(ScriptError::Transpile(format!("{err}: {details}")))
            }
        }
    }
}
