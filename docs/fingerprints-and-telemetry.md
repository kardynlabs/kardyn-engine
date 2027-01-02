# Project identity, bundle checks and CLI telemetry

These commands are available in development builds after v0.1.0.

## Project identity

`kardyn init` writes a random UUID to `kardyn.project` beside the entry scene.
Commit that file so teammates and build machines use the same ID. Moving or
renaming a game and running `init --force` preserve it. For a new game based
on a copy, omit that file and run `kardyn project-id path/to/new-game`.

Use `kardyn project-id path/to/game` to add an ID to an existing project
without changing the scene. Running it again prints the same ID. Scenes
without an adjacent ID still work and report a null project ID. They do
not contribute to distinct project counts.

The optional [metadata upgrade](v0.24.0.md) changes the file format while preserving the ID. Older tools require the original text file. When making an independent copy, exclude both `kardyn.project` and `kardyn.project.bak`.

## Check a package

```sh
kardyn package my-game/scene.toml --verify --out dist/my-game
kardyn verify dist/my-game
```

The package flag checks simulation determinism before writing files.
The separate verify command reads the v2 manifest and checks the files
without running game code. It rejects missing, modified and extra files
and symbolic links. Repackage v1 bundles with the new CLI to use this check.

| Field in kardyn-bundle.json | What it identifies |
| --- | --- |
| project_id | The shared project UUID, if present |
| engine_source_sha256 | Build-time digest of workspace manifests, lockfile, build scripts, crate source trees and SDK declarations |
| packager_sha256 | Exact CLI executable that created the package |
| content_sha256 | Digest of entry scene and replay paths plus sorted file paths, sizes and SHA-256 hashes |

The content digest excludes the project ID and build metadata. The source
digest excludes compiler flags, toolchains and external dependency source.
A rebuild for another target can have a different executable digest.
A different local CLI is reported as a mismatch. Supply `--engine PATH`
to require a match with a specific executable.

A manifest can be rewritten. A content match alone cannot authenticate the
author, identify a player's runtime or establish license compliance.

### Release signatures

Official desktop releases require signed binaries. The publish job checks the four native signatures against the repository key, checks all five archive digests and compiles the bundled WebAssembly module. From v0.12.0 onward it also checks the bundled guide version, required documentation and native sample scripts and replays. To repeat these checks, download all assets into an empty directory and run the following from a trusted checkout with Python 3.11 or newer, OpenSSL 3 and Node.js.

```sh
python3 scripts/verify-release.py downloads v0.12.0 --require-signed
```

Local builds can be unsigned. Omit `--require-signed` to allow missing signatures for those builds.

Set `KARDYN_SIGNING_KEY_FILE` to a private Ed25519 PEM key kept outside the
repository before running `scripts/package-release.sh` with OpenSSL 3.
The archive includes a detached signature over the lowercase hexadecimal
CLI SHA-256 digest and a raw 32-byte public key. Distribute the trusted
public key separately. A key from the same untrusted archive cannot
establish who signed it.

```sh
kardyn verify dist/my-game --engine ./kardyn \
  --signature ./kardyn.sig --public-key /trusted/kardyn.pub
```

This checks the specified executable and compares it to the digest claimed
in the manifest. It does not sign the game or prove the build history.

## Development telemetry

When configured, the CLI enables telemetry by default. To opt out before
using a project, run `kardyn telemetry disable`. To suppress it for a
single command, set `KARDYN_TELEMETRY=0` or `DO_NOT_TRACK=1`. Setting
`CI` also suppresses collection and delivery.

```sh
kardyn telemetry info
kardyn telemetry status
kardyn telemetry inspect
kardyn telemetry disable
kardyn telemetry enable
```

The first successful development command shows a notice and queues events
locally. No upload occurs on that first command. A subsequent development
command can start a background HTTPS request to PostHog US. The CLI attempts
one batch per UTC day. Later events wait for a subsequent day's activity.
There is no resident service. The local queue holds up to 100 events.
Entries seven days old are discarded on the next access. Disabling clears
the queue and installation ID. It cannot recall data already sent.

| Event | Trigger |
| --- | --- |
| project.active | Successful init, run, test, capture, video, inspect, profile or package |
| project.created | Initial scaffold without a previous project ID |
| project.packaged | Successful packaging, including local test builds |

Each event type is counted at most once per installation, project and UTC
day. Events contain a random installation ID, project UUID if available,
event ID, timestamp, engine version, operating system, CPU architecture
and 2D or 3D mode. These identifiers are pseudonymous. PostHog receives
the connection IP as part of network transport. The client requests no
GeoIP enrichment or person profile processing. The payload excludes
names, paths, source code, assets, logs, file hashes and license details.

Telemetry lives in the development CLI. The runtime and exported games
have no reporting code. The CLI skips entry scenes beside a bundle
manifest, verification commands and MCP sessions.

### Distributor configuration

Source builds without a project token remain offline. The CLI looks for
`posthog-token` in the Kardyn configuration directory (on Linux,
`$XDG_CONFIG_HOME/kardyn` or `~/.config/kardyn`). Set
`KARDYN_POSTHOG_TOKEN_FILE` at build time to embed a public US project
ingestion token. The release script defaults to the local token file
when present. Embedded tokens take precedence and are visible in the
binary. Never use a personal API key. Review notice and consent
requirements before distributing a telemetry-enabled build.

### Official desktop releases

The release workflow on this branch expects the GitHub Actions repository secret `KARDYN_POSTHOG_PROJECT_TOKEN` on official version tags. Supply only the public ingestion token from the Kardyn US project. The workflow checks that each Linux, Windows and Mac CLI contains that token before uploading the binaries. Missing or invalid configuration fails the official build. The Mac build embeds the token before the separate signing job. Manual branch builds, WebAssembly and ordinary source builds do not receive this secret.

This change applies to future tags built with the updated workflow. Existing release binaries are unchanged. Check a clean installation with `kardyn telemetry status`. The `configured` field reports token availability, while `enabled` also accounts for the user's preference and environment.

### Reading the dashboard

For private PostHog reporting, count unique distinct IDs on project.active
for active installations and unique non-null project IDs for active games.
Do the same for project.created and project.packaged. These measure
observed activity. Multiple devices, shared machines, copied IDs, opt-outs
and offline development affect counts. Packaging does not imply publication.
