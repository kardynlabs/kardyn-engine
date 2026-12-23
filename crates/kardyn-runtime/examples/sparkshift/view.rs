use super::{
    asset_root,
    game::{CELLS, Control, Pilot, Race},
};
use anyhow::Result;
use kardyn_core::{HudItem, Scene, TextAlign, WorldSnapshot};
use kardyn_net::{Client, Status};
use kardyn_runtime::Simulation;

pub fn board() -> Result<WorldSnapshot> {
    let mut scene = Scene::from_toml_str(include_str!("scene.toml"))?;
    let template = scene
        .entities
        .iter()
        .position(|e| e.name == "crystal")
        .ok_or_else(|| anyhow::anyhow!("Missing crystal template"))?;
    let crystal = scene.entities.remove(template);
    for node in 0..63 {
        let mut gem = crystal.clone();
        gem.name = format!("gem{node}");
        gem.transform.position = Pilot::spawn(node).position();
        if CELLS.contains(&node) {
            let render = gem
                .render
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Missing crystal sprite"))?;
            render.texture = Some("assets/cell.png".into());
            render.size = Some([0.33, 0.33, 0.1]);
        }
        scene.entities.insert(template + usize::from(node), gem);
    }
    Ok(Simulation::from_scene(scene, &asset_root())?.render_snapshot())
}

const MINT: [f32; 4] = [0.17, 1., 0.76, 1.];
const PINK: [f32; 4] = [1., 0.23, 0.39, 1.];
const WHITE: [f32; 4] = [0.88, 0.94, 1., 1.];

pub fn frame(board: &WorldSnapshot, client: &Client<Race>) -> WorldSnapshot {
    let mut frame = board.clone();
    let game = client.predicted().unwrap_or_default();
    let me = client.player().unwrap_or(0);
    let other = 1 - me;
    let mut positions = game.pilots.map(|p| p.position());
    if let Some((a, b, t)) = client.interpolate(4)
        && a.number == game.number
        && b.number == game.number
        && game.remaining != 0
    {
        let p = a.pilots[other].position();
        let q = b.pilots[other].position();
        positions[other] = std::array::from_fn(|i| p[i] + (q[i] - p[i]) * t);
    }
    frame.tick = client.latest().map_or(0, |(tick, _)| tick);
    frame.elapsed_secs = frame.tick as f64 / 60.;
    frame.entities.retain_mut(|entity| {
        match entity.name.as_str() {
            "jet" => {
                entity.position = positions[0];
                let pilot = game.pilots[0];
                let angle = match Control::toward(pilot.from, pilot.to) {
                    Control::Up => 90.,
                    Control::Left => 180.,
                    Control::Down => -90.,
                    _ => 0.,
                };
                entity.rotation = glam::Quat::from_rotation_z(f32::to_radians(angle)).to_array();
            }
            "rival" => entity.position = positions[1],
            name if name.starts_with("gem") => {
                let node = name[3..].parse::<u8>().unwrap();
                return game.remaining & (1u64 << node) != 0;
            }
            _ => {}
        }
        true
    });
    // Cover the solo scoreboard and version baked into the original circuit art.
    for (y, h) in [(0.094, 0.059), (0.918, 0.082)] {
        frame.hud.push(HudItem::Rect {
            x: 0.,
            y,
            w: 1.,
            h,
            color: [0.055, 0.075, 0.16, 1.],
        });
    }
    let mut label = |x, y, text: String, scale, color| {
        frame.hud.push(HudItem::Text {
            x,
            y,
            text,
            scale,
            color,
            align: TextAlign::Center,
        })
    };
    label(0.18, 0.11, format!("JET  {:03}", game.scores[0]), 1., MINT);
    label(
        0.5,
        0.11,
        format!("{:02} LEFT", game.remaining.count_ones()),
        1.,
        WHITE,
    );
    label(
        0.82,
        0.11,
        format!("DRONE  {:03}", game.scores[1]),
        1.,
        PINK,
    );
    let (status, hint, color) = match client.status() {
        Status::Connecting if client.player().is_some() => {
            ("RECONNECTING", "Trying to resume race", WHITE)
        }
        Status::Connecting => ("CONNECTING", "Finding server", WHITE),
        Status::Waiting => (
            "WAITING FOR RIVAL",
            "Match starts when both players join",
            WHITE,
        ),
        Status::Full => ("MATCH FULL", "Enter to retry", PINK),
        Status::Disconnected => ("CONNECTION LOST", "Enter for a fresh connection", PINK),
        Status::Playing if game.remaining == 0 => {
            let result = match game.scores[me].cmp(&game.scores[other]) {
                std::cmp::Ordering::Equal => "DRAW",
                std::cmp::Ordering::Greater => "YOU WIN",
                std::cmp::Ordering::Less => "RIVAL WINS",
            };
            (
                result,
                if game.rematch[me] {
                    "Waiting for rival"
                } else {
                    "Enter for a rematch"
                },
                WHITE,
            )
        }
        Status::Playing => (
            if me == 0 {
                "YOU ARE THE JET"
            } else {
                "YOU ARE THE DRONE"
            },
            "Hold arrows or WASD to steer",
            if me == 0 { MINT } else { PINK },
        ),
    };
    label(0.5, 0.85, status.to_owned(), 1.2, color);
    label(0.5, 0.886, hint.to_owned(), 0.89, WHITE);
    label(
        0.5,
        0.944,
        format!("KARDYN     /     CRYSTAL RACE     /     {:02}", game.number),
        0.75,
        MINT,
    );
    frame
}
