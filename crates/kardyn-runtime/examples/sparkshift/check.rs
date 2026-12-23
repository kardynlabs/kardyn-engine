use super::{
    asset_root,
    circuit::EXITS,
    game::{Control, Race},
    view,
};
use anyhow::{Result, ensure};
use kardyn_net::{Client, Server, Status};
use std::{collections::VecDeque, path::Path};

/// Head for the nearest remaining pickup, using only the local client's view.
pub fn bot(client: &Client<Race>) -> Control {
    let (Some(game), Some(me)) = (client.predicted(), client.player()) else {
        return Control::Idle;
    };
    if game.remaining == 0 {
        return Control::Rematch;
    }
    let p = game.pilots[me];
    if p.phase != 0 {
        return Control::toward(p.from, p.to);
    }
    let mut seen = 1u64 << p.from;
    let mut queue = VecDeque::from([(p.from, Control::Idle)]);
    while let Some((node, first)) = queue.pop_front() {
        if game.remaining & (1u64 << node) != 0 {
            return first;
        }
        for &next in EXITS[node as usize] {
            if seen & (1u64 << next) == 0 {
                seen |= 1u64 << next;
                queue.push_back((
                    next,
                    if first == Control::Idle {
                        Control::toward(node, next)
                    } else {
                        first
                    },
                ));
            }
        }
    }
    Control::Idle
}

pub fn run(capture: Option<&Path>) -> Result<()> {
    let mut s = Server::<Race>::bind("127.0.0.1:0".parse()?)?;
    let mut clients: [Client<Race>; 2] = [
        Client::connect(s.address()?)?,
        Client::connect(s.address()?)?,
    ];
    let mut ticks = 0;
    for tick in 1..=6000 {
        ticks = tick;
        for client in &mut clients {
            client.step(if client.latest().is_some_and(|(_, g)| g.remaining == 0) {
                Control::Idle
            } else {
                bot(client)
            })?;
        }
        s.step()?;
        if tick == 156
            && let Some(path) = capture
        {
            let frame = view::frame(&view::board()?, &clients[0]);
            kardyn_render::HeadlessRenderer::new()?.render_to_png(
                &frame,
                &frame.camera,
                540,
                960,
                Some(&asset_root()),
                path,
            )?;
        }
        if s.state().remaining == 0
            && clients
                .iter()
                .all(|c| c.latest().is_some_and(|(_, g)| g == s.state()))
        {
            break;
        }
    }
    let state = s.state();
    ensure!(
        state.remaining == 0
            && state.scores.iter().sum::<u16>() == 162
            && !state.scores.contains(&0),
        "race did not finish correctly: {state:?}"
    );
    for client in &clients {
        ensure!(
            client.status() == Status::Playing && client.latest().is_some_and(|(_, g)| g == state),
            "authoritative snapshot mismatch"
        );
    }
    let scores = state.scores;
    for _ in 0..10 {
        for client in &mut clients {
            client.step(Control::Rematch)?;
        }
        s.step()?;
    }
    ensure!(
        s.state().number == 2
            && clients
                .iter()
                .all(|c| c.latest().is_some_and(|(_, g)| g == s.state())),
        "rematch did not converge"
    );
    println!(
        "{}",
        serde_json::json!({"players":2,"ticks":ticks,"scores":scores,"crystals":61,"synchronized":true,"rematch":true,"network":clients.each_ref().map(Client::stats)})
    );
    Ok(())
}

#[test]
fn loopback_race() {
    run(None).unwrap();
}
