//! Fast in-process TypeScript-to-JavaScript transpilation via SWC.

use crate::ScriptError;
use swc_common::SourceMap;
use swc_common::errors::{EmitterWriter, Handler};
use swc_common::sync::Lrc;
use swc_ts_fast_strip::{Mode, Options};

/// Transpile TypeScript source into JavaScript ready for QuickJS-ng.
pub fn transpile_typescript(filename: &str, source: &str) -> Result<String, ScriptError> {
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
        Ok(out) => Ok(out.code),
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
