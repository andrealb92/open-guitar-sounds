# Contributing

Thanks for your interest in Open Guitar Sounds. This guide covers how to build, test and submit
changes. See [AGENTS.md](AGENTS.md) for the full code conventions.

## Prerequisites

- A stable Rust toolchain installed with [rustup](https://rustup.rs), including `rustfmt` and
  `clippy`.
- On Linux, the system packages used by CI (Debian/Ubuntu names):

  ```bash
  sudo apt-get install -y libasound2-dev libjack-jackd2-dev libgl-dev libx11-dev libxcb1-dev \
    libxcb-icccm4-dev libxcb-dri2-0-dev libx11-xcb-dev libxcursor-dev libxrandr-dev libxi-dev \
    libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev pkg-config cmake
  ```

## Build, test and lint

```bash
cargo build --workspace --release
cargo run -p ogs-app --release          # standalone app
cargo xtask bundle ogs-plugin --release # CLAP and VST3 bundles in target/bundled/

cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Run `fmt`, `clippy` and `test` before opening a pull request. CI runs the same checks on Linux,
macOS and Windows.

An optional `pre-push` hook runs these checks locally before every push. It checks the working tree
rather than the exact commits being pushed, so uncommitted changes can affect the result. Branch
deletions and tag pushes skip the checks because there is nothing to build or test. A `commit-msg`
hook drops AI co-author and session trailers from commit messages, because the history lists only
human authors. Enable both once per clone with `./tools/install-hooks.sh`; bypass them for a single
command with `git push --no-verify` or `git commit --no-verify`.

## Making changes

- Use [Conventional Commits](https://www.conventionalcommits.org), written in English.
- One logical change per pull request.
- Do not commit directly to `main`; open a pull request from a branch.
- Commit history lists only human authors: no AI co-author or session trailers.
- Repository artifacts (identifiers, comments, documentation, commit messages, issues and pull
  requests) are written in English.
- Keep dependency changes minimal and justified.
- Never commit secrets, credentials, `.env` files or binaries.

## Audio path rules

The audio path must be real-time safe. Do not add allocation, locks, file I/O, logging or syscalls
to code that runs on the audio thread (`process` and everything it calls). Keep DSP math in `f32`.

## UI strings

The plugin UI supports English (default), Portuguese (Brazil) and Spanish. Add every new UI string
in all three languages in `crates/ogs-plugin/src/i18n.rs`.

## Tests

Add tests when you fix DSP behavior or parameter handling. A test should fail without the fix and
pass with it.

## License

By contributing, you agree that your contributions are licensed under the MIT license that covers
the source code (see [LICENSE](LICENSE)). Note that compiled binaries are distributed under GPL-3.0;
see the License section of the [README](README.md#license).
