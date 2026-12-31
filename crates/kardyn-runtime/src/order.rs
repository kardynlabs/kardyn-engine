//! Isolated, opt-in diagnostics for order-sensitive script requests.
use super::Simulation;
use anyhow::{Result, ensure};
use kardyn_core::InputLog;
use kardyn_script::order::{Caller, TickTrace};
use serde::Serialize;
use std::{cell::RefCell, path::Path, rc::Rc};

#[derive(Serialize)]
struct Request {
    script: String,
    #[serde(flatten)]
    caller: Caller,
}

#[derive(Serialize)]
struct Conflict {
    scene: String,
    tick: u64,
    operation: &'static str,
    key: String,
    calls: [Request; 2],
}

#[derive(Serialize)]
pub struct OrderReport {
    schema_version: u32,
    ticks_checked: u64,
    truncated: bool,
    conflicts: Vec<Conflict>,
}

impl Simulation {
    /// Record competing requests without changing dispatch order or accessing player saves.
    /// The source VM may be replaced during a step, so retain its trace and scene metadata.
    pub fn check_script_order(
        path: impl AsRef<Path>,
        ticks: u64,
        replay: Option<InputLog>,
    ) -> Result<OrderReport> {
        ensure!(
            (1..=100_000).contains(&ticks),
            "order check requires 1 to 100000 ticks"
        );
        let mut sim = Self::from_scene_file_with_options(path, true, replay)?;
        let mut report = OrderReport {
            schema_version: 1,
            ticks_checked: ticks,
            truncated: false,
            conflicts: Vec::new(),
        };
        for _ in 0..ticks {
            let source = sim.core.clone();
            let trace = Rc::new(RefCell::new(TickTrace::default()));
            sim.scripts.trace_tick(trace.clone());
            sim.step_once()?;
            let trace = trace.borrow();
            report.truncated |= trace.truncated;
            let source = source.borrow();
            for (operation, key, calls) in trace.conflicts() {
                if report.conflicts.len() >= 128 {
                    report.truncated = true;
                    break;
                }
                report.conflicts.push(Conflict {
                    scene: source.scene.scene.name.clone(),
                    tick: source.clock.tick(),
                    operation,
                    key: key.to_owned(),
                    calls: calls.map(|caller| Request {
                        script: source.scene.scripts[caller.script_index].path.clone(),
                        caller,
                    }),
                });
            }
        }
        Ok(report)
    }
}
