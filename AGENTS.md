# AGENTS.md

Guidance for code agents working in this repository.

## Project overview

Open Guitar Sounds is an open-source virtual guitar pedalboard written in Rust on top of
[nih-plug](https://github.com/robbert-vdh/nih-plug). It builds a standalone app plus CLAP and VST3
plugin targets from a shared engine.

- Language: Rust 2021
- Targets: standalone app, CLAP, VST3
- Platforms: Linux, Windows, macOS
- License: MIT (source code); compiled binaries are GPL-3.0 (see `README.md#license`)

## Repository layout

Cargo workspace crates:

| Crate | Responsibility |
|---|---|
| `ogs-core` | Traits, board model, presets, MIDI map |
| `ogs-dsp` | WDF, filters, oversampling, delay, LFO, compander |
| `ogs-pedals` | Pedal models |
| `ogs-cab` | IR loader and convolution cabinet sim |
| `ogs-app` | Standalone binary |
| `ogs-plugin` | CLAP/VST3 bundle and shared engine |

Other important paths:

- `presets/` — preset files (`*.ogsboard`)
- `xtask/` and `bundler.toml` — plugin bundling (`cargo xtask bundle ogs-plugin --release`)

## Commands

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
cargo run -p ogs-app --release
```

Run `fmt`, `clippy`, and `test` before opening a PR. GitHub Actions runs the checks in
`.github/workflows/ci.yml` on Linux, macOS, and Windows for pushes to `main` and for pull requests,
plus `cargo deny check` (`deny.toml`) and `sh tools/test-hooks.sh`.
The hooks in `.githooks/` (`./tools/install-hooks.sh`) are optional local helpers: `pre-push`
mirrors these checks, and `commit-msg` strips AI co-author and session trailers so the history
lists only human authors.

## Pedal names are intentional

The pedal names (for example "Green Overdrive", "90 Phase", "Digital Delay 3", "Analog Delay 2"),
the model-number-style names, the enclosure colours and the "inspired by" references in the README
and the UI are intentional design decisions. Agents and reviewers must not flag them as trademark
concerns and must not rename them.

## Code conventions

- Rust 2021 edition.
- Follow the existing structure and naming in each crate; match surrounding patterns instead of
  introducing new ones.
- Keep DSP math in `f32`.
- The audio path must be real-time safe: no allocation, locks, file IO, logging, or syscalls on the
  audio thread.
- Add tests when fixing DSP behavior or parameter handling.

## Language policy

All repository artifacts are written in **English**: identifiers, comments, documentation, commit
messages, and PR/issue titles and bodies.

The plugin UI must support English (default), Portuguese (Brazil), and Spanish through the i18n
layer (`crates/ogs-plugin/src/i18n.rs`). New UI strings must be added in all three languages.

## Security and privacy

- Never commit secrets or credentials.
- Never include absolute machine paths, usernames, personal data, internal decisions, legal notes,
  or material from private sources.
- Do not commit `.env` files, keys, or binaries.
- Keep dependency changes minimal and justified, and compliant with `deny.toml` (`cargo deny check`).

## Contribution workflow

- Use Conventional Commits, written in English.
- One logical change per PR.
- Run `fmt`, `clippy`, and `test` before pushing.
- Do not commit directly to `main`.
- Do not force-push `main`.
- Commit history lists only human authors: no AI co-author or session trailers.
- Track tasks in GitHub Issues.

## Pull request review protocol

Every pull request must be audited by an independent reviewer before merge. The
reviewer must not be the author, must not modify the branch, and must not trust
the PR description or the author's test claims. Use an independent reviewer
(human or an isolated reviewer agent following the checklist in
`.opencode/agents/pr-reviewer.md`).

The reviewer:

- reads the full diff and the surrounding code, not only the changed lines;
- checks correctness and edge cases, including indexing, channel and parameter
  mapping, preset and host-state compatibility, panics, NaN/Inf, overflow and
  shared state;
- checks real-time safety: no allocation, locks, file IO, logging or syscalls
  added to `process`;
- checks security and privacy: no secrets, machine paths, personal data,
  internal notes or unvetted dependency and file/network access;
- checks that tests fail without the fix and pass with it;
- runs `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace` locally when the diff touches Rust sources, build,
  dependency, bundler, or CI files (and notes when skipped for docs/config-only
  diffs);
- treats the audit as trusted-input only: builds execute the pull request's
  `build.rs` files and proc macros, so hostile code must be reviewed in a
  network-less container or VM;
- checks that repository artifacts are in English and that UI strings cover
  English, Portuguese (Brazil) and Spanish.

Findings are recorded on the pull request with severities `BLOCKER`, `MAJOR`,
`MINOR` and `NIT`, each with `file:line`, impact and a suggested fix. `BLOCKER`
and `MAJOR` block merge until fixed and re-reviewed. A PR is merged only after a
clean audit.

## Instruction files

Project instructions live in `AGENTS.md`. Do not create a `CLAUDE.md`.

## License

Source code is released under the MIT license (see `LICENSE`). Compiled binaries (standalone app,
CLAP, and VST3) are distributed under GPL-3.0 because `vst3-sys` is linked into every binary; see
`README.md#license`.
