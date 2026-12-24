//! Native Sparkshift two-player race. See docs/multiplayer.md.
mod check;
mod circuit;
mod game;
mod view;

use anyhow::Result;
use clap::Parser;
use game::{Control, Race};
use kardyn_net::{Client, Server, Status};
use kardyn_render::{WindowConfig, WindowHost, run_windowed};
use std::{
    collections::BTreeSet,
    net::SocketAddr,
    path::PathBuf,
    time::{Duration, Instant},
};

// A portable build ships the assets directory beside the executable.
fn asset_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
        && dir.join("assets/circuit.png").is_file()
    {
        return dir.to_owned();
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/sparkshift")
}

const STEP: Duration = Duration::from_nanos(1_000_000_000 / 60);

#[derive(Parser)]
enum Command {
    /// Dedicated headless server. Bind a specific LAN interface to play across machines.
    Server {
        #[arg(default_value = "127.0.0.1:47717")]
        bind: SocketAddr,
        /// Accept browser players over WebSocket on this address.
        #[arg(long)]
        ws: Option<SocketAddr>,
    },
    /// Play locally and host a second player.
    Host {
        /// Fill the second slot with a loopback bot.
        #[arg(long)]
        bot: bool,
        #[arg(default_value = "127.0.0.1:47717")]
        bind: SocketAddr,
        /// Accept browser players over WebSocket on this address.
        #[arg(long)]
        ws: Option<SocketAddr>,
    },
    /// Join an existing host or dedicated server.
    Join {
        #[arg(default_value = "127.0.0.1:47717")]
        server: SocketAddr,
        /// Steer the windowed client automatically and print each completed race as JSON.
        #[arg(long)]
        autoplay: bool,
    },
    /// Connect a headless opponent. It votes to rematch automatically.
    Bot {
        #[arg(default_value = "127.0.0.1:47717")]
        server: SocketAddr,
        /// Report one final score as JSON and leave after a grace period.
        #[arg(long)]
        once: bool,
    },
    /// Run a bounded two-client match and emit a JSON report without opening a window.
    Check {
        /// Optional offscreen rendering of the opening race.
        #[arg(long)]
        capture: Option<PathBuf>,
    },
}

fn pace(next: &mut Instant) {
    *next += STEP;
    let now = Instant::now();
    if now.saturating_duration_since(*next) > STEP * 4 {
        *next = now;
    }
    std::thread::sleep(next.saturating_duration_since(now));
}

fn report(client: &Client<Race>, race: &Race) {
    println!(
        "{}",
        serde_json::json!({
            "player": client.player(), "scores": race.scores,
            "match": race.number, "remaining": race.remaining, "network": client.stats()
        })
    );
}

fn race_server(bind: SocketAddr) -> Result<Server<Race>> {
    let mut server = Server::bind(bind)?;
    // After a three-second timeout, keep the absent player's slot for ten seconds.
    server.set_reconnect_window(600)?;
    Ok(server)
}

fn run_bot(server: SocketAddr, once: bool) -> Result<()> {
    let mut client = Client::<Race>::connect(server)?;
    let mut next = Instant::now();
    let mut reported = None;
    loop {
        let input = if once && reported.is_some() {
            Control::Idle
        } else {
            check::bot(&client)
        };
        client.step(input)?;
        anyhow::ensure!(
            !matches!(client.status(), Status::Full | Status::Disconnected),
            "Bot connection ended: {:?}",
            client.status()
        );
        if let Some((_, race)) = client.latest()
            && race.remaining == 0
            && reported.is_none_or(|(number, _)| number != race.number)
        {
            report(&client, race);
            reported = Some((race.number, Instant::now()));
        }
        if once && reported.is_some_and(|(_, end)| end.elapsed() >= Duration::from_secs(1)) {
            client.leave()?;
            return Ok(());
        }
        pace(&mut next);
    }
}

fn main() -> Result<()> {
    let (server, addr, bot, autoplay) = match Command::parse() {
        Command::Bot { server, once } => return run_bot(server, once),
        Command::Check { capture } => return check::run(capture.as_deref()),
        Command::Server { bind, ws } => {
            let mut server = race_server(bind)?;
            if let Some(ws) = ws {
                println!(
                    "Sparkshift WebSocket listening on {}",
                    server.enable_websocket(ws)?
                );
            }
            println!("Sparkshift server listening on {}", server.address()?);
            let mut next = Instant::now();
            loop {
                server.step()?;
                pace(&mut next);
            }
        }
        Command::Join { server, autoplay } => (None, server, None, autoplay),
        Command::Host { bind, bot, ws } => {
            anyhow::ensure!(
                !bind.ip().is_unspecified(),
                "Choose loopback or your LAN interface for host mode"
            );
            let mut server = race_server(bind)?;
            if let Some(ws) = ws {
                println!(
                    "Sparkshift WebSocket listening on {}",
                    server.enable_websocket(ws)?
                );
            }
            let addr = server.address()?;
            println!("Sparkshift host listening on {addr}");
            (
                Some(server),
                addr,
                bot.then(|| Client::connect(addr)).transpose()?,
                false,
            )
        }
    };
    let host = Host {
        bot,
        server,
        addr,
        client: Client::connect(addr)?,
        board: view::board()?,
        last_enter: false,
        resuming: false,
        autoplay,
        reported: None,
    };
    run_windowed(
        WindowConfig {
            title: format!("Sparkshift / Crystal Race   {addr}"),
            window_title: None,
            width: 432,
            height: 768,
            asset_root: Some(asset_root()),
        },
        host,
    )?;
    Ok(())
}

struct Host {
    bot: Option<Client<Race>>,
    server: Option<Server<Race>>,
    addr: SocketAddr,
    client: Client<Race>,
    board: kardyn_core::WorldSnapshot,
    last_enter: bool,
    resuming: bool,
    autoplay: bool,
    reported: Option<u32>,
}
impl WindowHost for Host {
    fn fixed_dt(&self) -> f32 {
        1. / 60.
    }
    fn step_tick(&mut self, keys: &BTreeSet<String>) -> Result<()> {
        let enter = keys.contains("Enter");
        // Try the original socket once. After a failed resume, Enter explicitly
        // abandons that session and creates a fresh client.
        if self.client.status() == Status::Disconnected
            && !self.resuming
            && self.client.player().is_some()
        {
            self.client.reconnect()?;
            self.resuming = true;
        } else if enter
            && !self.last_enter
            && matches!(self.client.status(), Status::Disconnected | Status::Full)
        {
            self.client.leave()?;
            self.client = Client::connect(self.addr)?;
            self.reported = None;
            self.resuming = false;
        }
        self.last_enter = enter;
        let input = if self.autoplay {
            check::bot(&self.client)
        } else if enter {
            Control::Rematch
        } else {
            [
                ("ArrowUp", "KeyW", Control::Up),
                ("ArrowDown", "KeyS", Control::Down),
                ("ArrowLeft", "KeyA", Control::Left),
                ("ArrowRight", "KeyD", Control::Right),
            ]
            .into_iter()
            .find(|(arrow, key, _)| keys.contains(*arrow) || keys.contains(*key))
            .map(|(_, _, control)| control)
            .unwrap_or_default()
        };
        self.client.step(input)?;
        match self.client.status() {
            Status::Playing => self.resuming = false,
            Status::Waiting => {
                self.resuming = false;
                self.reported = None;
            }
            _ => {}
        }
        if self.autoplay
            && let Some((_, race)) = self.client.latest()
            && race.remaining == 0
            && self.reported != Some(race.number)
        {
            report(&self.client, race);
            self.reported = Some(race.number);
        }
        if let Some(bot) = &mut self.bot {
            bot.step(check::bot(bot))?;
        }
        if let Some(s) = &mut self.server {
            s.step()?;
        }
        Ok(())
    }
    fn snapshot(&self) -> kardyn_core::WorldSnapshot {
        view::frame(&self.board, &self.client)
    }
    fn debug_stats_summary(&self) -> Option<String> {
        let stats = self.client.stats();
        Some(match (stats.snapshot_age, stats.ack_delay) {
            (Some(age), Some(ack)) => format!(
                "net age {age}t  ack {ack}t  pending {}  stale {}",
                stats.pending_inputs, stats.stale_snapshots
            ),
            _ => format!("net {:?}", self.client.status()),
        })
    }
    fn check_hot_reload(&mut self) -> Result<bool> {
        Ok(false)
    }
    fn on_reset(&mut self) -> Result<()> {
        Ok(())
    }
    fn on_exit(&mut self) -> Result<()> {
        self.client.leave()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(autoplay: bool) -> Result<(Host, Host)> {
        let server = race_server("127.0.0.1:0".parse()?)?;
        let addr = server.address()?;
        let host = |server| -> Result<Host> {
            Ok(Host {
                bot: None,
                server,
                addr,
                client: Client::connect(addr)?,
                board: view::board()?,
                last_enter: false,
                resuming: false,
                autoplay,
                reported: None,
            })
        };
        Ok((host(Some(server))?, host(None)?))
    }

    #[test]
    fn autoplay_reports_each_race_and_votes_to_rematch() -> Result<()> {
        let (mut a, mut b) = hosts(true)?;
        let idle = BTreeSet::new();
        for number in 1..=2 {
            for _ in 0..6000 {
                a.step_tick(&idle)?;
                b.step_tick(&idle)?;
                if a.reported == Some(number) && b.reported == Some(number) {
                    break;
                }
            }
            for host in [&a, &b] {
                assert_eq!(host.reported, Some(number));
                let (_, race) = host.client.latest().unwrap();
                assert_eq!(race.remaining, 0);
                assert_eq!(race.scores.iter().sum::<u16>(), 162);
            }
        }
        Ok(())
    }

    #[test]
    fn interrupted_window_rejoins_the_same_race() -> Result<()> {
        let (mut a, mut b) = hosts(false)?;
        let idle = BTreeSet::new();
        let right = BTreeSet::from(["KeyD".to_string()]);
        for _ in 0..40 {
            a.step_tick(&right)?;
            b.step_tick(&idle)?;
        }
        let slot = b.client.player().unwrap();
        let before = a.server.as_ref().unwrap().state().clone();
        assert!(before.scores.contains(&10));
        for _ in 0..kardyn_net::TIMEOUT_TICKS + 8 {
            a.step_tick(&idle)?;
        }
        // Let the suspended client drain queued state and detect the outage.
        for _ in 0..kardyn_net::TIMEOUT_TICKS + 12 {
            b.step_tick(&idle)?;
            if b.resuming {
                break;
            }
        }
        assert!(b.resuming);
        for _ in 0..20 {
            a.step_tick(&idle)?;
            b.step_tick(&idle)?;
        }
        assert_eq!(b.client.status(), Status::Playing);
        assert!(!b.resuming);
        assert_eq!(b.client.player(), Some(slot));
        assert_eq!(b.client.latest().unwrap().1.scores, before.scores);
        assert_eq!(b.client.latest().unwrap().1.remaining, before.remaining);
        Ok(())
    }

    #[test]
    fn keyboard_hosts_render_synchronized_scores_and_handle_exit() -> Result<()> {
        let (mut a, mut b) = hosts(false)?;
        let idle = BTreeSet::new();
        let right = BTreeSet::from(["KeyD".to_string()]);
        let down = BTreeSet::from(["ArrowDown".to_string()]);
        for _ in 0..16 {
            a.step_tick(&idle)?;
            b.step_tick(&idle)?;
        }
        for _ in 0..30 {
            a.step_tick(&right)?;
            b.step_tick(&down)?;
        }
        for _ in 0..12 {
            a.step_tick(&idle)?;
            b.step_tick(&idle)?;
        }
        let state = a.server.as_ref().unwrap().state();
        assert_eq!(state.scores, [10, 2]);
        for client in [&a.client, &b.client] {
            assert_eq!(client.predicted().as_ref(), Some(state));
        }
        assert!(a.debug_stats_summary().unwrap().contains("net age"));
        let first = a.snapshot();
        let second = b.snapshot();
        assert_eq!(first.entities, second.entities);
        assert!(
            !first
                .entities
                .iter()
                .any(|e| e.name == "gem22" || e.name == "gem48")
        );
        b.on_exit()?;
        for _ in 0..6 {
            a.step_tick(&idle)?;
        }
        assert_eq!(a.client.status(), Status::Waiting);
        Ok(())
    }
}
