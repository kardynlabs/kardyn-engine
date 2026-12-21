//! Filesystem decisions needed to replay a committed session after live edits.
use super::*;
use anyhow::ensure;

struct Visit {
    path: PathBuf,
    scene: Scene,
    scripts: ScriptSnapshot,
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Position {
    requests: usize,
    visits: usize,
}

#[derive(Default)]
struct History {
    // A script may test a missing scene or queue several requests in one tick.
    // Only the last accepted request actually creates a new simulation.
    requests: Vec<(PathBuf, bool)>,
    visits: Vec<Visit>,
    committed: Position,
    replay: Option<Position>,
    diverged: bool,
}

/// Per-session history. Ordinary games and benchmarks do not retain scene copies.
#[derive(Default, Clone)]
pub struct SceneHistory(Rc<RefCell<History>>);

impl SceneHistory {
    /// Keep only transitions made by successful commands for the next recovery.
    pub fn commit(&self) {
        let mut h = self.0.borrow_mut();
        h.committed = Position {
            requests: h.requests.len(),
            visits: h.visits.len(),
        };
    }

    pub fn replay<T>(&self, rebuild: impl FnOnce() -> Result<T>) -> Result<T> {
        {
            let mut h = self.0.borrow_mut();
            let end = h.committed;
            h.requests.truncate(end.requests);
            h.visits.truncate(end.visits);
            h.replay = Some(Position::default());
            h.diverged = false;
        }
        let result = rebuild();
        let mut h = self.0.borrow_mut();
        let cursor = h.replay.take();
        let value = result?;
        ensure!(
            !h.diverged && cursor == Some(h.committed),
            "scene history diverged during rollback"
        );
        Ok(value)
    }

    pub(super) fn request(&self, path: &Path) -> bool {
        let mut h = self.0.borrow_mut();
        if let Some(cursor) = &mut h.replay {
            let index = cursor.requests;
            cursor.requests += 1;
            if let Some((expected, accepted)) = h.requests.get(index)
                && expected == path
            {
                return *accepted;
            }
            h.diverged = true;
            return false;
        }
        let accepted = path.is_file();
        h.requests.push((path.to_owned(), accepted));
        accepted
    }

    pub(super) fn next_visit(&self) -> Result<Option<(PathBuf, Scene, ScriptSnapshot)>> {
        let mut h = self.0.borrow_mut();
        let Some(cursor) = &mut h.replay else {
            return Ok(None);
        };
        let index = cursor.visits;
        cursor.visits += 1;
        let v = h
            .visits
            .get(index)
            .context("unexpected scene transition during rollback")?;
        Ok(Some((v.path.clone(), v.scene.clone(), v.scripts.clone())))
    }

    pub(super) fn is_replaying(&self) -> bool {
        self.0.borrow().replay.is_some()
    }

    pub(super) fn record_visit(&self, path: &Path, scene: Scene, sim: &Simulation) {
        self.0.borrow_mut().visits.push(Visit {
            path: path.to_owned(),
            scene,
            scripts: sim.script_snapshot(),
        });
    }
}
