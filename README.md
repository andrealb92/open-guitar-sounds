<p align="center">
  <img src="assets/logo/ogs-logo-horizontal.svg" alt="Open Guitar Sounds" width="520">
</p>

# Open Guitar Sounds

Open-source virtual guitar pedalboard written in Rust with [nih-plug](https://github.com/robbert-vdh/nih-plug).

- **Targets:** standalone app, CLAP and VST3
- **OS:** Linux, macOS and Windows
- **License:** MIT source; compiled binaries are GPL-3.0 (see [License](#license))

## MVP pedals

| Generic name | Inspired by | Type |
|---|---|---|
| Green Overdrive | Ibanez TS-808 / TS-9 Tube Screamer | Overdrive |
| Amber Distortion | Boss DS-1 Distortion | Distortion |
| Blue Chorus/Vibrato | Boss CE-1 Chorus Ensemble | Modulation |
| 90 Phase | MXR Phase 90 | Phaser |
| Digital Delay 3 | Boss DD-3 Digital Delay | Delay |
| Analog Delay 2 | Boss DM-2 Delay | Delay |
| Cab Sim | Generic IR cabinet simulator pedal | Cabinet |

The UI can display generic names, inspired-by names, or both. No manufacturer logos or artwork are included.

## Features

- Serial pedal chain with reorderable slots and per-pedal bypass.
- UI localization: English (default), Portuguese (Brazil) and Spanish, selectable in the editor. Fixed
  UI chrome is localized; these strings intentionally stay English: the `On`, `Vibrato` and `Hold`
  toggle labels, the `MIDI <` / `MIDI >` navigation labels, the Name Mode values (`Generic`,
  `Inspired`, `Both`), the native file-dialog filter (`Open Guitar Sounds Board`) and the pedal
  faceplate silkscreen (`CHECK`, `OUTPUT`, `INPUT`, `REPEAT RATE`, `NORMAL/EFFECT`,
  `VIBRATO/CHORUS`, `HOLD`) and the stamped model names (`OVERDRIVE`, `DISTORTION`,
  `CHORUS ENSEMBLE`, `DIGITAL DELAY`, `ANALOG DELAY`, `CAB SIM`), which reproduce the original
  hardware print.
- Input and output gain with peak/RMS meters. Peak meters release by time (to 1/e in about 300 ms),
  so the fall time does not depend on the host block size; resetting the plugin clears the meters.
- Preset save/load in the portable `*.ogsboard` format, shared between the standalone app and the plugin.
- MIDI CC mapping with MIDI learn, Program Change preset loading and per-pedal bypass.
  - MIDI CC, MIDI learn and Program Change edits are kept between audio blocks, so a preset,
    bypass or parameter change applied over MIDI is not undone by the host parameters on the
    next block.
  - Program Change `N` loads `NN.ogsboard` (two digits, for example `07.ogsboard`) from the
    per-user presets folder described below, then from the legacy folder. The host's working
    directory is not searched.
  - The host and UI parameters can lag behind the board until the matching parameter moves.
    Saving a preset from the UI stores the host parameter values.
  - The MIDI map lives in `open-guitar-sounds/midi-map.json` under the platform config directory:
    `$XDG_CONFIG_HOME` (when absolute), then `$HOME/.config`, on Linux;
    `$HOME/Library/Application Support` on macOS; `%APPDATA%` (when absolute), then the home
    directory's `AppData\Roaming`, on Windows. The home directory is `$HOME`, or `%USERPROFILE%`
    when `HOME` is unset. Program Change presets live in `open-guitar-sounds/presets/NN.ogsboard`
    in the same directory.
  - The old `~/.config/open-guitar-sounds/` location is only a read-only fallback: its MIDI map is
    used only when the platform location has no file, and its presets are tried only when the
    platform location has no loadable copy. A stale file there is ignored once the new location has
    one. Nothing is written through this fallback; every write targets the platform config
    directory. On Linux that directory is the same `~/.config/open-guitar-sounds` path by default,
    so the fallback only points elsewhere when `$XDG_CONFIG_HOME` is set.
  - The map is replaced atomically only when it changes (a successful learn, a preset load or a
    Program Change); changes made while the editor is closed are only written on unload. Atomic
    replacement keeps readers from seeing a partially written file, but power-loss durability is not
    guaranteed.
  - The map is read once per instance, the first read is final whatever its result, and concurrent
    writers are serialized so the last writer wins. A crash or hard host termination cannot run the
    unload path, so the last few seconds of changes may be lost. The editor tick reads the dirty flag
    instead of cloning and rewriting the map every few seconds, and a failed write backs off before
    retrying.
  - The map is global to the user, not stored per instance in the host state; per-instance
    persistence is a follow-up.
  - Host automation wins over a MIDI override for the same parameter once that parameter changes.
- Parameter changes are smoothed per sample: global gains, delay time/feedback/level, the drive and
  distortion amounts, chorus depth/level and cab output glide instead of stepping. Tone and other
  filter coefficients still update once per block and are not smoothed; the Amber Distortion
  gain-stage shelf is recomputed per block and is only constant above `dist ≈ 0.25` (24 dB), so a
  jump below that still steps.
- Applying a preset or Program Change resets the pedal state (delay lines and filter state) and
  applies the preset pedal parameters immediately instead of gliding from the previous patch; the
  global input/output gains still glide over 10 ms.
- Sample rates: 44.1, 48, 88.2 and 96 kHz.
- Cabinet simulation with a built-in synthetic impulse response and WAV IR loading in the engine.
- Real-time oriented audio path: keep heap allocations, locks, file I/O, and logging out of the audio thread.

## Build

Prerequisite: a stable Rust toolchain installed with [rustup](https://rustup.rs).

```bash
cargo build --workspace --release
```

Run the standalone app:

```bash
cargo run -p ogs-app --release
```

The plugin target is `ogs-plugin`, built as a `cdylib` that exports CLAP and VST3. Create the plugin bundles with [`nih_plug_xtask`](https://github.com/robbert-vdh/nih-plug/tree/master/nih_plug_xtask):

```bash
cargo xtask bundle ogs-plugin --release
```

The `Open Guitar Sounds.clap` and `Open Guitar Sounds.vst3` bundles are written to `target/bundled/`. Only macOS bundling has been verified so far; the same command is expected to work on Linux and Windows, but those platforms are unverified. The display name comes from `bundler.toml`. Note: the xtask looks for the workspace root by walking up from the current directory, so run it from a checkout that is not nested inside another Cargo workspace. The `target/bundled` output path is relative to the outermost workspace root.

Identifiers: the CLAP plugin id is `io.github.andrealb92.open-guitar-sounds`. On macOS, `nih_plug_xtask`
writes a fixed `Info.plist` (`com.nih-plug.<package>`, version `1.0.0`) and `bundler.toml` cannot
change it, so `cargo xtask bundle` patches the bundles afterwards: `CFBundleIdentifier` becomes
`io.github.andrealb92.open-guitar-sounds.clap` or `.vst3` (distinct per bundle), and
`CFBundleShortVersionString` and `CFBundleVersion` become the workspace version. The bundles are
then ad-hoc signed again, because editing `Info.plist` invalidates the signature.

macOS signing: on macOS the bundler already applies an ad-hoc signature, which is enough to load the plugin locally on Apple Silicon. To re-sign manually, run `codesign --force --deep -s - "target/bundled/Open Guitar Sounds.vst3"` (and the same for the `.clap`). Distributing builds to other machines requires a Developer ID signature and notarization, which this repository does not configure.

Copy the bundles to the host's plugin folder (for example `~/Library/Audio/Plug-Ins/VST3` and `~/Library/Audio/Plug-Ins/CLAP` on macOS).

## Tests and lint

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI runs these checks, plus a release build, on Linux, macOS and Windows for pushes to `main` and for
pull requests (see `.github/workflows/ci.yml`); a separate job runs `cargo deny check`, and a small
job runs `tools/test-hooks.sh` to check the git hooks. The
repository also ships optional local hooks: a `pre-push` hook that mirrors the three checks above
and aborts the push if any of them fails (it checks the working tree, and branch deletions and tag
pushes skip the checks), and a `commit-msg` hook that removes AI co-author and session trailers from
commit messages. Enable both once per clone:

```bash
./tools/install-hooks.sh
```

This runs `git config core.hooksPath .githooks`. To skip the hooks for a single command, use
`git push --no-verify` or `git commit --no-verify`.

## Dependency checks

Git dependencies (`nih_plug`, `nih_plug_vizia`) are pinned with an explicit `rev` in the workspace
`Cargo.toml`; bump it deliberately and update `Cargo.lock` in the same change. Advisories, licenses,
duplicate crates and sources are checked with [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)
using `deny.toml`. CI runs the check; to run it locally:

```bash
cargo install cargo-deny --locked
cargo deny check
```

Duplicate versions pulled in by upstream are reported as warnings, and the documented exceptions
(two upstream advisories and the GPL-3.0 `vst3-sys` crate, which is linked into every binary, see
[License](#license)) are explained in `deny.toml`.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). To report a security issue, see [SECURITY.md](SECURITY.md).

## Project layout

```text
crates/
  ogs-core/    traits, board model, presets, MIDI map
  ogs-dsp/     WDF, filters, oversampling, delay lines, LFO, compander
  ogs-pedals/  pedal models
  ogs-cab/     IR loader and convolution cabinet simulator
  ogs-app/     standalone binary
  ogs-plugin/  CLAP/VST3 plugin, shared engine and GUI
presets/       example board preset
tools/         git hook installer
xtask/         plugin bundling (cargo xtask)
```

## License

- **Source code:** MIT. See [LICENSE](LICENSE).
- **Compiled binaries (standalone app, CLAP and VST3):** distributed under the GPL-3.0. The
  GPL-3.0 [`vst3-sys`](https://github.com/robbert-vdh/vst3-sys) crate is a normal dependency of
  `nih_plug`, so it is linked into every binary this repository builds, not only the VST3 plugin.
  Anyone who redistributes these binaries must follow the GPL-3.0 terms, including making the
  corresponding source available.

Open Guitar Sounds is an independent project and is not affiliated with or endorsed by any guitar pedal manufacturer; product names and trademarks belong to their respective owners and are used only to describe the inspiration behind each pedal.
