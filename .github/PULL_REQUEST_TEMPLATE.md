## Summary

<!-- Describe what this change does, why it is needed, and link any related issue (for example, Fixes #123). -->

- **Base commit:** `<!-- output of: git rev-parse --short origin/main -->`
- **Crates / areas touched:** `<!-- e.g. kardyn-physics, kardyn-render, sdk, examples -->`

## Verification

<!-- List the commands run and their results. Include new or updated regression tests. -->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets --locked -- -D warnings`
- [ ] `cargo test --workspace --locked`
- [ ] `cargo build --locked --target wasm32-unknown-unknown --release -p kardyn-wasm`
- [ ] Strict TypeScript check on `sdk/kardyn.d.ts` and `examples/*/*.ts` (if scripts or SDK changed)

## Third-Party Material

<!-- List any third-party code, crates, or assets introduced and their licenses, or write "None". -->

None.

## Checklist

- [ ] No secrets, private game assets, or local build artifacts (`dist/`, `out/`) are included in the diff or commit history.
- [ ] `sdk/kardyn.d.ts` and documentation are updated if public APIs or CLI flags changed.
- [ ] I have read [CONTRIBUTING.md](CONTRIBUTING.md) and signed the [CLA](CLA.md) (in a PR comment or linked existing signature).
