# Contributing to Kardyn

Bug reports, fixes, features, tests, documentation, agent skills, and new examples are welcome. All changes to `main` go through pull requests with passing CI checks. Do not push directly to `main`.

For bug reports, use the repository issue template and include the commit/version, platform, exact command, expected result, and a minimal scene that reproduces the problem (without private assets).

## Agent Skills

If you use a coding agent to build games with Kardyn or contribute to the engine, load the bundled skills in `skills/`:

- [`skills/kardyn-game-dev/SKILL.md`](skills/kardyn-game-dev/SKILL.md): building, scripting, capturing, and packaging 2D/3D games.
- [`skills/kardyn-mcp-testing/SKILL.md`](skills/kardyn-mcp-testing/SKILL.md): driving `kardyn mcp` and headless CLI tests for state, raycast, visual, profile, and determinism checks.
- [`skills/kardyn-contribute/SKILL.md`](skills/kardyn-contribute/SKILL.md): engine crate boundaries, PR workflow, verification gates, and merge checklist.

## Branching Workflow

1. Fork [kardynlabs/kardyn-engine](https://github.com/kardynlabs/kardyn-engine) (or create a branch directly if you have write access) and branch off `main`:
   ```sh
   git fetch origin
   git switch -c fix/short-descriptive-name origin/main
   ```
   Use descriptive branch prefixes: `feat/`, `fix/`, `docs/`, `refactor/`, `test/`, or `ci/`.
2. Keep each branch focused on one logical change.
3. Include a regression test for every bug fix and keep [`sdk/kardyn.d.ts`](sdk/kardyn.d.ts) and [`docs/architecture.md`](docs/architecture.md) in sync when public APIs change.

## Check the proposed 1.0 contract

The v1.0.0-beta tag freezes the documented CLI, MCP schemas and SDK declarations marked `stable-candidate` for compatibility testing. Keep fixes compatible with this baseline. Document any unavoidable change and its migration steps before updating the tests. Experimental APIs can still change.

```sh
cargo test --locked -p kardyn-cli --bin kardyn public_contract
cargo test --locked -p kardyn-cli --test public_contract
cargo test --locked -p kardyn-cli --test mcp_contract
```

The first test prints removed and added lines for the [command baseline](crates/kardyn-cli/tests/contracts/cli.txt). It covers visible commands and options, positional arguments, defaults, value choices and direct conflicts. Exercise validation and error paths separately, including numeric bounds and options that require other flags.

The second test checks the SDK embedded in the CLI and in both sample projects. It also runs a metadata upgrade and reads the diagnostic, validation and replay reports. The SDK digest includes comments, target annotations and experimental declarations, with line endings normalized. A digest change calls for review. It does not grant stable status to experimental features.

The MCP test starts the stdio server, compares all eight input schemas against the [tool baseline](crates/kardyn-cli/tests/contracts/mcp.json) and drives Signal Drift. It checks that rejected calls preserve the current tick and that continuing the replay agrees with a fresh CLI run.

Compare the change against the previous published version. Include a reproducer, migration guidance and results from the [upgrade checks](docs/upgrade-checks.md) before changing a baseline. Preserve the existing project ID and test loading real saves on a copy. During the beta and release candidate, keep stable installer defaults on the last verified stable version.

## Build and Verification

Requirements: stable Rust (edition 2024 support), CMake, a C++ compiler, and Clang/libclang.

See [`docs/architecture.md`](docs/architecture.md) for crate boundaries. Before opening or updating a pull request, run the same checks enforced by [CI](.github/workflows/ci.yml):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --exclude kardyn-render --locked
cargo test -p kardyn-render --locked -- --test-threads=1
python3 -B -m unittest discover -s scripts -p 'test_*.py'
cargo build --locked --target wasm32-unknown-unknown --release -p kardyn-wasm
```

If you modified `sdk/kardyn.d.ts` or any example script, run strict TypeScript checks as well:

```sh
npx --yes -p typescript bash -c '
  set -euo pipefail
  for f in examples/*/*.ts; do
    if [ "$(basename "$f")" = "constants.ts" ]; then continue; fi
    tsc --noEmit --strict --target ES2022 --module ESNext --moduleResolution bundler --allowImportingTsExtensions --lib ES2022 sdk/kardyn.d.ts "$f"
  done
'
```

## Opening a Pull Request

1. Target `kardynlabs/kardyn-engine:main` and complete every section of [`.github/PULL_REQUEST_TEMPLATE.md`](.github/PULL_REQUEST_TEMPLATE.md).
2. Identify the base commit, summarize the change, and include build/test results.
3. List any third-party material and its license. Keep secrets, local outputs (`dist/`, `out/`), and private game assets out of the branch and git history.
4. Review the copyright and patent grants, then sign the [CLA](CLA.md) in a PR comment or link your existing signature. Mark modified source files or list them in the patch.

For a [commercial game](COMMERCIAL-USE.md), submit all engine changes before commercial distribution or monetization. A complete submission with a signed CLA is sufficient even if the patch is never merged.

## Maintainer Review and Merge Policy

`main` is protected by pull request review and required CI status checks:

- CI runs `Format, Clippy, WASM, TypeScript`, `Test (Linux x86_64)` and `Test (Windows x86_64)`. The macOS and iOS jobs are disabled.
- **Ownership:** [`.github/CODEOWNERS`](.github/CODEOWNERS) routes reviews to `@youhanasheriff`.
- **CLA verification:** Maintainers verify a signed [CLA](CLA.md) before merging external contributions.
- **Merge strategy:** Use **Squash and merge** by default to keep `main` linear and easy to bisect.

## Publish a 1.0 preview on the sites

Keep the stable installer pins and versioned guides on v0.29.0 during beta and RC.
After the GitHub prerelease is published, download its assets into a fresh directory.
Use the tested commit SHA from the release run and a new output file for each tag.

```sh
python3 scripts/verify-preview.py "$tag" "$commit" "$assets" "$record"
```

This checks the public tag, release channels, download hashes, archives and native
signatures. Complete the platform smoke tests before copying the same record to
`docs/scripts/preview.json` and `website/src/preview.json` in the workspace.
Regenerate the landing page, build both sites and run the local cross-site link check.
Replace the beta record with the RC record only after verifying the RC. Set both
files to `null` to withdraw a preview or when publishing stable 1.0.
