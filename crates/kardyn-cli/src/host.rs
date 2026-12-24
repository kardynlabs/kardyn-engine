//! Relay authoritative per-slot controls. Scene scripts run on the clients.
use crate::{fingerprint, project};
use anyhow::{Context, Result, ensure};
use kardyn_net::{Game, Server, Snapshot};
use kardyn_script::network::LocalInput;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Write},
    net::SocketAddr,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

const SCRIPT_SESSION_PROTOCOL: u32 = 0x4B44_4E01;
const TICK: Duration = Duration::from_nanos(16_666_667);

#[derive(clap::Args)]
pub(crate) struct Options {
    /// Validate this scene file or project directory before listening.
    scene: Option<PathBuf>,
    /// WebSocket bind address. Use 127.0.0.1:0 for a local ephemeral port.
    #[arg(long, value_name = "ADDR")]
    ws: SocketAddr,
    /// UDP bind address for the same player slots.
    #[arg(long, value_name = "ADDR", default_value = "127.0.0.1:0")]
    udp: SocketAddr,
    /// Number of connected players required to start a match.
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(2..=8))]
    players: u8,
    /// Check the fixed script session protocol ID (0x4B444E01).
    #[arg(long, default_value_t = SCRIPT_SESSION_PROTOCOL, value_parser = protocol_id)]
    protocol_id: u32,
    /// Stop after this many server ticks. Omit to run until interrupted.
    #[arg(long, value_name = "N")]
    ticks: Option<u64>,
}

fn protocol_id(value: &str) -> Result<u32, std::num::ParseIntError> {
    match value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => value.parse(),
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(bound = "[LocalInput; N]: Serialize + DeserializeOwned")]
struct ScriptSessionState<const N: usize> {
    inputs: [LocalInput; N],
}

impl<const N: usize> Default for ScriptSessionState<N> {
    fn default() -> Self {
        Self {
            inputs: [LocalInput::default(); N],
        }
    }
}

impl<const N: usize> Snapshot for ScriptSessionState<N>
where
    Self: Serialize + DeserializeOwned,
{
    type Input = LocalInput;
    const ID: u32 = SCRIPT_SESSION_PROTOCOL;
}

impl<const N: usize> Game<N> for ScriptSessionState<N>
where
    Self: Serialize + DeserializeOwned,
{
    fn advance(&mut self, inputs: [LocalInput; N]) {
        self.inputs = inputs.map(|mut input| {
            input.axes = input.axes.map(|v| {
                if v.is_finite() {
                    v.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            });
            input
        });
    }
}

pub(crate) fn run(options: Options) -> Result<()> {
    ensure!(
        options.protocol_id == SCRIPT_SESSION_PROTOCOL,
        "--protocol-id must match the fixed script session protocol {SCRIPT_SESSION_PROTOCOL} (0x4B444E01)"
    );
    if let Some(scene) = &options.scene {
        let entry = project::entry_path(scene)?;
        project::Graph::discover(&entry, None, true)?;
        fingerprint::project(entry.parent().context("scene has no parent")?)
            .context("checking kardyn.project")?;
    }
    match options.players {
        2 => run_server::<2>(options),
        3 => run_server::<3>(options),
        4 => run_server::<4>(options),
        5 => run_server::<5>(options),
        6 => run_server::<6>(options),
        7 => run_server::<7>(options),
        8 => run_server::<8>(options),
        _ => unreachable!("clap validates player capacity"),
    }
}

fn run_server<const N: usize>(options: Options) -> Result<()>
where
    ScriptSessionState<N>: Game<N>,
{
    let mut server = Server::<ScriptSessionState<N>, N>::bind(options.udp)
        .with_context(|| format!("binding UDP to {}", options.udp))?;
    let ws = server
        .enable_websocket(options.ws)
        .with_context(|| format!("binding WebSocket to {}", options.ws))?;
    println!("Kardyn host UDP listening on {}", server.address()?);
    println!("Kardyn host WebSocket listening on {ws}");
    io::stdout().flush()?;

    let mut deadline = Instant::now();
    for _ in 0..options.ticks.unwrap_or(u64::MAX) {
        server.step()?;
        deadline += TICK;
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
    Ok(())
}
