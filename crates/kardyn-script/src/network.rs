//! Bounded data exchanged between hosted scripts and a native session driver.
use super::*;

pub const MAX_PLAYERS: usize = 32;
pub const MAX_INPUT_JSON_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalInput {
    pub buttons: u32,
    pub axes: [f32; 2],
}
impl LocalInput {
    pub fn valid(&self) -> bool {
        self.axes
            .iter()
            .all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlayerInput {
    pub player_id: u32,
    pub input: LocalInput,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionSnapshot {
    pub online: bool,
    pub tick: u32,
    pub local_player_id: Option<u32>,
    pub players: Vec<PlayerInput>,
}
impl SessionSnapshot {
    pub fn valid(&self) -> bool {
        self.players.len() <= MAX_PLAYERS
            && self.players.iter().all(|p| p.input.valid())
            && self
                .players
                .iter()
                .enumerate()
                .all(|(i, p)| !self.players[..i].iter().any(|q| q.player_id == p.player_id))
            && (self.online || (self.local_player_id.is_none() && self.players.is_empty()))
    }
}

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    bridge: &Object<'js>,
    host: Rc<RefCell<dyn ScriptHost>>,
) -> rquickjs::Result<()> {
    let h = host.clone();
    bridge.set(
        "_networkSnapshot",
        Function::new(ctx.clone(), move || {
            serde_json::to_string(&h.borrow().network_snapshot()).unwrap_or_else(|_| {
                "{\"online\":false,\"tick\":0,\"localPlayerId\":null,\"players\":[]}".to_owned()
            })
        })?,
    )?;
    bridge.set(
        "_networkSubmitInput",
        Function::new(ctx.clone(), move |json: String| {
            if json.len() > MAX_INPUT_JSON_BYTES {
                return false;
            }
            serde_json::from_str::<LocalInput>(&json)
                .ok()
                .filter(LocalInput::valid)
                .is_some_and(|input| host.borrow_mut().network_submit_input(input))
        })?,
    )?;
    Ok(())
}
