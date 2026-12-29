# Contributing

Please open an issue before you write a larger change.

**Contributor agreement:** outside code needs an agreement that also lets the maintainer offer Lith under other licences. It is not written yet, so ask first.

## Build

You need a current stable [Rust toolchain](https://rustup.rs).

- **Linux:** on Debian or Ubuntu, `build-essential pkg-config libclang-dev libpipewire-0.3-dev libspa-0.2-dev libasound2-dev`. Running and testing also need `ffmpeg`.
- **Windows:** the MSVC build tools, and FFmpeg with `libx264` on `PATH` for the tests.

```sh
cargo build --release -p lith-client
```

## Checks

Run these before every commit. CI runs them too, and treats Clippy warnings as errors.

```sh
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Say what you could not test. Do not claim a speed-up without a measurement.

## Commits

- One logical change per commit, and each one builds and passes the checks.
- Imperative subject, prefixed with the part it changes: `recorder: Keep audio gaps`.
- Say why the change is needed.
- Keep refactoring apart from changes in behaviour.
- Never commit secrets or generated files.

Keep changes small: no speculative features, and no new dependency without a reason.
