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

## Build and Verification

Requirements: stable Rust (edition 2024 support), CMake, a C++ compiler, and Clang/libclang.

See [`docs/architecture.md`](docs/architecture.md) for crate boundaries. Before opening or updating a pull request, run the same checks enforced by [CI](.github/workflows/ci.yml):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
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
