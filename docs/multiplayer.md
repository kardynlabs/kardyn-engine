# Native multiplayer preview

Sparkshift Crystal Race tests the native [kardyn-net](../crates/kardyn-net/src/lib.rs)
crate with a playable [Rust example](../crates/kardyn-runtime/examples/sparkshift/main.rs).
For a prebuilt game, follow the [desktop archive instructions](v0.17.0.md).
The commands below use the engine source checkout. In a desktop archive,
replace `cargo run --locked -p kardyn-runtime --example sparkshift --` with
`./examples/sparkshift/sparkshift` or `.\examples\sparkshift\sparkshift.exe`.
For native and browser clients in the same match, see [Sparkshift Crystal Race](browser.md#sparkshift-crystal-race). The hosted maze demo remains single-player.

## Play

For one person, run a host with a second client controlled by a bot.

```sh
cargo run --locked -p kardyn-runtime --example sparkshift -- host --bot
```

For two people, run the following commands in separate terminals. The first
window hosts the match. The second joins over UDP on 127.0.0.1:47717.

```sh
cargo run --locked -p kardyn-runtime --example sparkshift -- host
cargo run --locked -p kardyn-runtime --example sparkshift -- join
```

For two machines on a trusted LAN, append the host's actual LAN address and port
to both commands, for example `host 192.168.1.7:47717` and `join 192.168.1.7:47717`.
Use the same build on both machines. For a dedicated process, use `server`
instead of `host` and start two clients with `join`. A `bot` can replace either
client. The dedicated server runs without a window or graphics device.
Stop it with Ctrl+C. Keep the host window open when using hosted play.

- Hold WASD or an arrow key to move. Release to stop. Reverse mid-corridor
  or hold a turn until the next junction.
- The mint jet and pink drone race for 61 pickups. Regular crystals pay two
  points and gold cells pay ten. Players can pass through each other.
  If both reach a pickup on the same tick they split the points.
- The higher score wins when the board is empty. Press Enter to vote for
  another round. Both players must agree. The bot votes automatically.
- Sparkshift has two players. A window tries to resume its original connection
  automatically after three seconds without a snapshot. The server reserves
  a timed-out player's slot for another ten seconds. The game continues while
  that player is absent. If the attempt fails or the lobby is full, press
  Enter for a fresh connection. A received leave or an expired reservation
  ends the race and the remaining player waits for a new rival.

## Test a standalone build

Copy the Sparkshift executable and the `assets` folder from
`crates/kardyn-runtime/examples/sparkshift/` into the same directory. The scene
is embedded. Run `sparkshift check --capture race.png` from a writable directory
to check rendering. Use `sparkshift join HOST:PORT --autoplay` to play through
the windowed client with automatic steering. It prints a JSON score after each
race, votes to rematch and keeps the window open until you close it.

To package a local build with its artwork, instructions, licenses and checksum,
run these commands from the repository root. On Windows append `.exe` to the
binary path and use the Python launcher available on your machine.

```sh
cargo build --locked --release -p kardyn-runtime --example sparkshift
python3 scripts/package-sparkshift.py target/release/examples/sparkshift out/sparkshift.zip
```

## Verify without a display

```sh
cargo test --locked -p kardyn-net
cargo run --locked -p kardyn-net --release --example soak
cargo test --locked -p kardyn-runtime --test network_script_session
cargo test --locked -p kardyn-runtime --example sparkshift
cargo run --locked -p kardyn-runtime --example sparkshift -- check
python3 scripts/test-sparkshift.py target/debug/examples/sparkshift
```

The bounded `check` command runs two clients and a server on ephemeral loopback
ports for at most 6,000 match ticks plus a short rematch check. It exits nonzero
if the race stalls, either player fails to score, the total differs from 162,
the final snapshots disagree or the rematch fails. It prints JSON on success.
Add `--capture out/race.png` after `check` for an optional offscreen frame.
Only the capture needs a graphics adapter.

The Python test uses the built example binary. Adjust its path for a custom
Cargo target directory or Windows. It starts three separate processes and
relays one client's traffic in both directions, adding 35 to 71 ms per packet
and dropping every fifth datagram. Both bots must report the same final score.
Individual scores depend on packet timing. The test closes its own processes.
The Rust tests also cover reordered and duplicate packets, stale inputs,
malformed traffic, held controls, timeouts, new opponents and a third client.

The [soak example](../crates/kardyn-net/examples/soak.rs) runs four clients
and then eight clients on loopback. Each run applies 4,000 ticks of changing
controls, drops one client's traffic through timeout, resumes that client,
checks synchronized state and replaces the players. It reports elapsed time
and tick counts as JSON. It runs as fast as possible on one machine.

## Inspect a connection

Press F3 in Sparkshift or read `Client::stats()` in a native game. The
headless `check` and `bot` reports include the same readings under `network`.
The Python relay test prints the direct client first and the impaired client
second. In Sparkshift one tick is about 16.7 ms.

- `snapshot_age` counts ticks since the last accepted server update.
- `ack_delay` measures how old the acknowledged input was when that update
  arrived. It includes the server tick schedule. Both timing fields are
  null until the first snapshot arrives.
- `pending_inputs` counts controls still buffered for prediction.
- `snapshots` counts accepted updates. `stale_snapshots` counts duplicates
  and late arrivals discarded for this session. Neither measures packet loss.

## Native integration

Implement `Snapshot` for the small serializable state that each client receives.
Give it a unique protocol ID and a typed input whose default is neutral.
If the server can share the whole state, implement `Game::advance` on the same
type and use `Server::bind`. Otherwise use `Server::bind_with` and implement
`Authority` on a separate server object. Keep textures and other local
presentation data outside the replicated state. The [race rules](../crates/kardyn-runtime/examples/sparkshift/game.rs)
use integer positions on a graph and a 63-bit pickup mask. The [view](../crates/kardyn-runtime/examples/sparkshift/view.rs)
maps those positions to a Kardyn scene and renders a HUD using `WindowHost`.

Choose the same capacity on each peer. The default is two. For four players,
implement `Game<4>` with `advance(&mut self, inputs: [Self::Input; 4])` or
`Authority<4>` and instantiate `Server::<Arena, 4>` and `Client::<State, 4>`.
A session starts when all slots are ready. Supported capacities are 2 through 8.
An incompatible capacity or protocol times out during the handshake.

1. Call `Server::step` once per fixed tick. Each peer must echo its assigned
   token from its original endpoint. The server applies only the newest input
   per player, advances the game once and acknowledges the input sequence in
   its snapshots. In Sparkshift the server runs at 60 Hz and sends complete
   snapshots at 30 Hz plus lobby transitions.
2. Call `Client::step` at the same tick rate. Treat inputs as held controls.
   Brief packet loss holds the last control for up to six ticks including the
   receiving tick. At 180 ticks of silence the endpoint times out.
3. Use `latest` for authoritative scores and outcomes. `predicted` clones the
   newest snapshot and replays up to 32 unacknowledged inputs through the
   game's local movement rule. `interpolate(4)` returns two snapshots and a
   blend factor for the remote player. Never blend across a rematch.
4. Bump `Snapshot::ID` for incompatible changes. Use `valid` to reject invalid
   state before prediction. Each endpoint drains at most 64 packets per tick.
   Each versioned JSON datagram, including its envelope, must fit in 1,200 bytes.

### Resume a session

Before the first join, call `server.set_reconnect_window(600)?` to reserve a
timed-out slot for 600 more server ticks. Zero disables this behavior by default.
The maximum is 1,800 ticks. Keep calling `step` on the server. The missing
player receives neutral input while everyone else can continue playing.

When the client reports `Status::Disconnected`, call `client.reconnect()?`
on the original client and continue stepping until a fresh snapshot confirms
the slot. This requires the same socket, address and token. Input accumulated
during the outage is discarded. A process restart or a changed network
endpoint needs a new connection. A leave is a best-effort UDP message. If it
is lost, timeout and reservation rules still apply.

### Hosted scripts

The [script bridge](network-scripting.md) exposes one session snapshot and
one local input per simulation tick. A [four-player test](../crates/kardyn-runtime/tests/network_script_session.rs)
shows how to drive real UDP clients from TypeScript with a native Rust host.

## Replicate scene transforms

The [replication example](../crates/kardyn-runtime/examples/replication.rs)
runs a Box2D scene and a Jolt scene. Each has one authoritative simulation
and two UDP clients. Run it without a display from the engine checkout.

```sh
cargo run --locked -p kardyn-runtime --example replication
```

The command emits one JSON record per mode. It checks that the received
positions converge with the server, a local marker stays untouched and
disconnecting one peer resets the other to the initial scene.

1. Construct a [SceneReplication](../crates/kardyn-runtime/src/replication.rs)
   layout on each machine with the same scene name, mode, fixed timestep and
   list of entity names. For example, use
   `SceneReplication::new(&sim, &["north", "south"])?`. Each name needs an
   existing local template. Local entity IDs and scene order may differ.
2. In `Authority::tick`, clamp player inputs to game limits and step the server's
   `Simulation`. In `Authority::reset`, restore a fresh world. The server calls
   reset when both players become ready and when the game returns to the lobby.
3. In `Authority::snapshot`, return a state containing `layout.capture(&sim)?`.
   The server builds one snapshot per broadcast. Each frame includes selected
   world positions, rotations, scales and presence. Movement uses the same
   physics poses as the renderer. Local tags, asset paths, scripts, cameras
   and save state stay on their respective machines.
4. Call `SceneFrame::valid` in `Snapshot::valid`. Use `layout.render` for a
   single frame or pass the samples and fraction from `Client::interpolate`
   to `layout.interpolate`. Both methods verify the layout and return a new
   render snapshot. Always supply the original local template, so an entity
   can reappear after removal. This does not modify local physics.
5. The server includes an absent entry on every broadcast after a despawn.
   If a name returns with a new entity generation, the view switches to the
   replacement at its sample time. It never blends the old object into the
   replacement, even if the removal packet was lost.

SceneFrame wire version 2 stores entity names separately from packed transforms.
The representation preserves the exact float bits, including signed zero.
Older frames are incompatible. Change the enclosing `Snapshot::ID` when
upgrading a game that embedded the previous format. The replication example
uses `0x5245_0002`. Both peers need the same build.

Run `cargo test --locked -p kardyn-runtime --lib replication -- --nocapture`
for measured packet sizes and real loopback checks. The complete packet needs
room for the session envelope, entity names and packed pose data. An oversized
packet returns `InvalidInput`. There is no fragmentation or partial update.
Large groups of identical pickups can use a bit mask as in Sparkshift.

## Replicate components and animation

The [UDP integration test](../crates/kardyn-runtime/tests/replicated_state_session.rs)
sends health and a running animation to two peers, preserves their local
components and verifies that stale samples cannot overwrite them.

Use a separate [StateReplication](../crates/kardyn-runtime/src/replicated_state.rs)
layout on the sender and each receiver. Configure matching local entity names,
component keys and optional allowed clips. Use `capture` to produce a complete
`StateFrame` and `apply` to validate a newer frame before changing the receiver.
A missing selected key clears that key. Unselected components stay local.
Create a fresh receiver if the authority changes or the simulation tick resets.

This synchronizes manual playback state. Animation graphs, blends, events,
assets and local entity creation stay with the application. Keep the selected
set small enough for the transport envelope. The frame's structural limits
do not increase the UDP datagram limit.

## Limits

Use loopback or a trusted private LAN only. Session tokens distinguish
connections but do not authenticate players or encrypt traffic. There is no
public matchmaking, NAT traversal, reliable event delivery, host migration
or recovery after restarting a client. Browser transport, arbitrary prefab
spawning and replication of entire animation state machines remain open.
Test the native client builds on each target platform before distributing a game.
