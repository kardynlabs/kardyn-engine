# Contributing to Kardyn

Bug reports, small fixes, tests, documentation and new examples are welcome.
For a bug report, include the revision, platform, command, expected result
and a minimal scene that reproduces the problem. Remove private assets first.

## Build and test

Fork [Kardyn](https://github.com/youhanasheriff/kardyn) and clone your fork.
Use stable Rust with edition 2024 support, CMake, a C++ compiler and Clang
with libclang. From the repository root, run

```sh
git switch -c fix-scene-loading
cargo build --locked -p kardyn-cli
cargo run --locked -p kardyn-cli -- test --headless examples/bounce-2d/scene.toml
```

See the [architecture guide](docs/architecture.md) for crate boundaries.
Keep changes focused and include a regression test for a bug fix. Before
submitting, run

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

## Open a pull request

1. Target the official repository's main branch. Identify the base commit,
   explain the change and include build instructions and test results.
2. List third-party material and its license. Keep secrets and private game
   content out of the branch and its history.
3. Review the copyright and patent grants, then sign the [CLA](CLA.md) in a comment or link your existing signature.
   Mark modified source files or list them in the patch. Maintainers should verify each contributor's signature before merging.

For a [commercial game](COMMERCIAL-USE.md), submit all engine changes
before commercial distribution or monetization. A complete submission
with a signed CLA is sufficient even if the patch is never merged.
