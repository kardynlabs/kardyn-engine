# Hosted script session bridge

In a native game, the Rust host stages one session snapshot before each fixed
tick. TypeScript reads it through `world.network` and can submit one local
input. The host owns transport and authority. The standalone WebAssembly
crate does not host TypeScript scripts.

The [four-player integration test](../crates/kardyn-runtime/tests/network_script_session.rs)
connects this API to `kardyn-net` over UDP. The examples below show each side
of the bridge.

```ts
import type { WorldApi } from "./sdk/kardyn";

export function onFixedUpdate(world: WorldApi): void {
  const session = world.network.snapshot();
  if (!session.online) return;
  for (const player of session.players) {
    // Apply player.input to game-specific logic.
  }
  world.network.submitInput({ buttons: 1, axes: [0.5, 0] });
}
```

```rust
use kardyn_script::network::{LocalInput, PlayerInput, SessionSnapshot};
fn drive(sim: &mut kardyn_runtime::Simulation) -> anyhow::Result<()> {
    let snapshot = SessionSnapshot {
        online: true,
        tick: 42, // Session tick selected by the driver, independent of world.tick.
        local_player_id: Some(7),
        players: vec![PlayerInput {
            player_id: 8,
            input: LocalInput { buttons: 1, axes: [0.5, 0.0] },
        }],
    };
    assert!(sim.set_network_snapshot(snapshot));
    sim.step_once()?;
    if let Some(input) = sim.take_network_input() {
        // Send or process input using the host's own session implementation.
    }
    Ok(())
}
```

The generic script bridge accepts up to 32 distinct player IDs. The native UDP transport supports up to eight players. Each input has a `u32` buttons bitset and two finite axes in `[-1, 1]`. Invalid snapshots are rejected without replacing a previously staged snapshot. Script input has the same constraints and rejects unknown fields. An offline snapshot cannot contain players or a local ID.

A staged snapshot applies to the next fixed tick only. With no snapshot,
scripts see an offline session with tick zero, no local ID and no players.
Initialization and detached reload evaluation are offline. Scripts receive
a copy of the snapshot, so changes to it stay local to the script.

Each successful submission replaces the prior input for that tick.
`take_network_input` consumes it. The next tick discards any unread input.
Stage the snapshot and consume the result each tick, even when simulating
several ticks per render frame. A host that needs deterministic replay must
record and reproduce network state and submissions separately from the
engine's input replay.
