//! Development CLI only. Never attach paths, names, fingerprints or free text.
use crate::{Command, fingerprint};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use kardyn_core::{PhysicsMode, Scene};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use uuid::Uuid;

const ENDPOINT: &str = "https://us.i.posthog.com/i/v1/analytics/events";
const NOTICE: &str = "Kardyn development telemetry uses PostHog US. It reports pseudonymous installation and project IDs, activity, version, platform and 2D/3D mode. No game files or paths. Run 'kardyn telemetry disable' to opt out or 'kardyn telemetry inspect' to review pending events.";
const LIMIT: usize = 100;

#[derive(clap::Subcommand)]
pub enum Action {
    Status,
    Info,
    Enable,
    Disable,
    Inspect,
}

pub struct Activity {
    scene: PathBuf,
    kind: Kind,
}
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Kind {
    #[serde(rename = "project.created")]
    Created,
    #[serde(rename = "project.active")]
    Active,
    #[serde(rename = "project.packaged")]
    Packaged,
}
pub fn activity(c: &Command) -> Option<Activity> {
    let (scene, kind) = match c {
        Command::Init { dir, .. } => (
            dir.join("scene.toml"),
            if dir.join("kardyn.project").exists() {
                Kind::Active
            } else {
                Kind::Created
            },
        ),
        Command::Package { scene, .. } => (scene.clone(), Kind::Packaged),
        Command::Bench(_) => return None, // Avoid telemetry writes and network traffic in measurements.
        Command::Test { scene, .. }
        | Command::Run { scene, .. }
        | Command::Inspect { scene, .. }
        | Command::Profile { scene, .. }
        | Command::Video { scene, .. }
        | Command::Capture { scene, .. } => (scene.clone(), Kind::Active),
        _ => return None,
    };
    Some(Activity { scene, kind })
}

#[derive(Serialize, Deserialize)]
struct Event {
    uuid: Uuid,
    timestamp: DateTime<Utc>,
    event: Kind,
    project: Option<Uuid>,
    mode: PhysicsMode,
    version: String,
}
#[derive(Default, Serialize, Deserialize)]
struct State {
    disabled: bool,
    installation: Option<Uuid>,
    last_attempt: Option<DateTime<Utc>>,
    pending: Vec<Event>,
    seen: Vec<(Option<Uuid>, Kind)>,
    day: Option<chrono::NaiveDate>,
}
impl State {
    fn enqueue(
        &mut self,
        now: DateTime<Utc>,
        project: Option<Uuid>,
        kind: Kind,
        mode: PhysicsMode,
    ) {
        if self.day != Some(now.date_naive()) {
            self.seen.clear();
            self.day = Some(now.date_naive());
        }
        self.pending
            .retain(|e| now - e.timestamp < chrono::Duration::days(7));
        for event in [Kind::Active, kind] {
            if self.seen.contains(&(project, event)) || self.seen.len() >= LIMIT {
                continue;
            }
            self.seen.push((project, event));
            if self.pending.len() >= LIMIT {
                self.pending.remove(0);
            }
            self.pending.push(Event {
                event,
                uuid: Uuid::now_v7(),
                timestamp: now,
                project,
                mode,
                version: kardyn_core::VERSION.into(),
            });
        }
    }
    fn batch(&self) -> Vec<Value> {
        self.pending
            .iter()
            .map(|e| {
                json!({
                    "uuid":e.uuid,"event":e.event,"distinct_id":self.installation,
                    "timestamp":e.timestamp.to_rfc3339_opts(SecondsFormat::Millis,true),
                    "options":{"process_person_profile":false},
                    "properties":{"project_id":e.project,"mode":e.mode,"engine_version":e.version,
                        "os":env::consts::OS,"arch":env::consts::ARCH,"$geoip_disable":true}
                })
            })
            .collect()
    }
}
fn location() -> Result<PathBuf> {
    Ok(dirs::config_dir()
        .context("no config directory")?
        .join("kardyn"))
}
fn token(dir: &Path) -> Option<String> {
    let embedded = include_str!(concat!(env!("OUT_DIR"), "/project-token"));
    let raw = if embedded.is_empty() {
        fs::read_to_string(dir.join("posthog-token")).ok()?
    } else {
        embedded.to_owned()
    };
    let value = raw.trim();
    (value.starts_with("phc_")
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_'))
    .then(|| value.into())
}
fn blocked() -> bool {
    env::var_os("CI").is_some()
        || env::var("DO_NOT_TRACK").as_deref() == Ok("1")
        || env::var("KARDYN_TELEMETRY")
            .is_ok_and(|v| matches!(v.to_lowercase().as_str(), "0" | "false" | "off"))
}

fn update<T>(dir: &Path, change: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
    fs::create_dir_all(dir)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("telemetry.lock"))?;
    lock.lock()?;
    let path = dir.join("telemetry.json");
    let mut state: State = if path.try_exists()? {
        serde_json::from_slice(&fs::read(&path)?)?
    } else {
        State::default()
    };
    state
        .pending
        .retain(|e| Utc::now() - e.timestamp < chrono::Duration::days(7));
    let result = change(&mut state)?;
    let out = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(out.as_file(), &state)?;
    out.persist(path)?;
    Ok(result)
}

pub fn manage(action: Action) -> Result<()> {
    if matches!(action, Action::Info) {
        println!("{NOTICE}");
        return Ok(());
    }
    let dir = location()?;
    update(&dir, |s| {
        match action {
            Action::Disable => {
                *s = State {
                    disabled: true,
                    ..Default::default()
                }
            }
            Action::Enable => {
                s.disabled = false;
                println!("{NOTICE}");
            }
            Action::Inspect => {
                println!("{}", serde_json::to_string_pretty(&s.batch())?);
                return Ok(());
            }
            _ => {}
        }
        println!(
            "{}",
            json!({"enabled":!s.disabled && !blocked() && token(&dir).is_some(),
            "preference":if s.disabled{"disabled"}else{"enabled"},"environment_blocked":blocked(),
            "configured":token(&dir).is_some(),"pending":s.pending.len(),"endpoint":ENDPOINT})
        );
        Ok(())
    })
}

pub fn record(a: Activity) -> Result<()> {
    if blocked() {
        return Ok(());
    }
    let dir = location()?;
    if token(&dir).is_none() {
        return Ok(());
    }
    let root = a.scene.parent().context("missing scene directory")?;
    if root.join("kardyn-bundle.json").exists() {
        return Ok(());
    }
    let due = update(&dir, |s| {
        if s.disabled {
            return Ok(false);
        }
        let first = s.installation.is_none();
        let now = Utc::now();
        let id = fingerprint::project(root)?;
        let due = !first
            && s.last_attempt
                .is_none_or(|t| t.date_naive() < now.date_naive());
        if s.day == Some(now.date_naive()) && s.seen.contains(&(id, a.kind)) {
            return Ok(due && !s.pending.is_empty());
        }
        let mode = Scene::from_file(&a.scene)?.scene.mode;
        if first {
            eprintln!("{NOTICE}");
            s.installation = Some(Uuid::new_v4());
        }
        s.enqueue(now, id, a.kind, mode);
        // Allow an opt-out before the first transmission.
        Ok(due)
    })?;
    if due {
        std::process::Command::new(env::current_exe()?)
            .arg("send-telemetry")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    Ok(())
}

pub fn send() -> Result<()> {
    if blocked() {
        return Ok(());
    }
    let dir = location()?;
    let Some(key) = token(&dir) else {
        return Ok(());
    };
    let now = Utc::now();
    let batch = update(&dir, |s| {
        if s.disabled
            || s.pending.is_empty()
            || s.last_attempt
                .is_some_and(|t| t.date_naive() >= now.date_naive())
        {
            return Ok(vec![]);
        }
        s.last_attempt = Some(now);
        Ok(s.batch())
    })?;
    if batch.is_empty() {
        return Ok(());
    }
    let response = post(ENDPOINT, &key, batch, now)?;
    update(&dir, |s| {
        s.pending.retain(|e| {
            !matches!(
                response["results"][e.uuid.to_string()]["result"].as_str(),
                Some("ok" | "warning" | "drop")
            )
        });
        Ok(())
    })
}

fn post(endpoint: &str, key: &str, batch: Vec<Value>, now: DateTime<Utc>) -> Result<Value> {
    let sdk = concat!("kardyn-cli/", env!("CARGO_PKG_VERSION"));
    let client = reqwest::blocking::Client::builder();
    #[cfg(test)]
    let client = client.no_proxy();
    let client = client
        .user_agent(sdk)
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let body = json!({"created_at":now.to_rfc3339_opts(SecondsFormat::Millis,true),"batch":batch});
    let response = client
        .post(endpoint)
        .bearer_auth(key)
        .header("PostHog-Sdk-Info", sdk)
        .header("PostHog-Request-Id", Uuid::now_v7().to_string())
        .header("PostHog-Attempt", "1")
        .header(
            "PostHog-Request-Timestamp",
            now.to_rfc3339_opts(SecondsFormat::Millis, true),
        )
        .json(&body)
        .send()?
        .error_for_status()?
        .json::<Value>()?;
    ensure!(response["results"].is_object(), "missing ingestion results");
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    #[test]
    fn deduplicates_daily_and_expires_offline_events() {
        let mut s = State::default();
        let id = Some(Uuid::new_v4());
        let now = Utc::now();
        for _ in 0..3 {
            s.enqueue(now, id, Kind::Created, PhysicsMode::Mode2D);
        }
        assert_eq!(s.pending.len(), 2);
        let batch = s.batch();
        assert_eq!(s.batch(), batch);
        s.enqueue(
            now + chrono::Duration::days(1),
            id,
            Kind::Active,
            PhysicsMode::Mode2D,
        );
        assert_eq!(s.pending.len(), 3);
        s.enqueue(
            now + chrono::Duration::days(8),
            id,
            Kind::Packaged,
            PhysicsMode::Mode3D,
        );
        assert_eq!(s.pending.len(), 2);
        for _ in 0..200 {
            s.enqueue(
                now + chrono::Duration::days(8),
                Some(Uuid::new_v4()),
                Kind::Active,
                PhysicsMode::Mode3D,
            );
        }
        assert_eq!(s.pending.len(), LIMIT);
    }

    #[test]
    fn local_capture_receives_only_allowlisted_properties() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut s = State {
            installation: Some(Uuid::new_v4()),
            ..Default::default()
        };
        let now = Utc::now();
        s.enqueue(now, Some(Uuid::new_v4()), Kind::Active, PhysicsMode::Mode3D);
        let id = s.pending[0].uuid.to_string();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut size = 0;
            let mut auth = false;
            let mut headers = std::collections::HashSet::new();
            for line in reader.by_ref().lines() {
                let line = line.unwrap().to_lowercase();
                if line.is_empty() {
                    break;
                }
                if let Some(n) = line.strip_prefix("content-length: ") {
                    size = n.parse().unwrap();
                }
                if let Some((name, _)) = line.split_once(':') {
                    headers.insert(name.to_string());
                }
                auth |= line == "authorization: bearer fixture";
            }
            assert!(auth);
            for header in [
                "user-agent",
                "content-type",
                "posthog-sdk-info",
                "posthog-request-id",
                "posthog-attempt",
                "posthog-request-timestamp",
            ] {
                assert!(headers.contains(header), "{header}");
            }
            let mut bytes = vec![0; size];
            reader.read_exact(&mut bytes).unwrap();
            let b: Value = serde_json::from_slice(&bytes).unwrap();
            let e = &b["batch"][0];
            assert_eq!(e["event"], "project.active");
            assert_eq!(e["options"]["process_person_profile"], false);
            let props = e["properties"].as_object().unwrap();
            assert_eq!(props.len(), 6);
            for key in [
                "project_id",
                "mode",
                "engine_version",
                "os",
                "arch",
                "$geoip_disable",
            ] {
                assert!(props.contains_key(key));
            }
            let result =
                json!({"results":{(e["uuid"].as_str().unwrap()):{"result":"ok"}}}).to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                result.len(),
                result
            )
            .unwrap();
        });
        let response = post(
            &format!("http://{addr}/i/v1/analytics/events"),
            "fixture",
            s.batch(),
            now,
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(response["results"][id]["result"], "ok");
    }
}
