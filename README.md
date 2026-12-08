# midimap

[![Test](https://github.com/a-skua/midimap/actions/workflows/test.yaml/badge.svg)](https://github.com/a-skua/midimap/actions/workflows/test.yaml)
[![Release](https://github.com/a-skua/midimap/actions/workflows/release.yaml/badge.svg)](https://github.com/a-skua/midimap/actions/workflows/release.yaml)
[![midimap on crates.io](https://img.shields.io/crates/v/midimap?label=midimap)](https://crates.io/crates/midimap)
[![midimap-gui on crates.io](https://img.shields.io/crates/v/midimap-gui?label=midimap-gui)](https://crates.io/crates/midimap-gui)

Map MIDI events (notes, CC) to keyboard shortcuts on macOS and Linux.

Inspired by [midistroke](https://github.com/charlieroberts/midiStroke/),
rewritten in Rust with active dependencies.

## Requirements

- macOS or Linux (X11; Wayland is not supported by the underlying input library)
- Platform setup:
  - **macOS**: grant **Accessibility permission** — System Settings →
    Privacy & Security → Accessibility → enable your terminal or the
    midimap binary
  - **Linux (Debian/Ubuntu)**: install ALSA and libxdo dev headers
    ```bash
    sudo apt-get install libasound2-dev libxdo-dev
    ```

## Install

### From [crates.io](https://crates.io/crates/midimap)

Requires Rust (install via [rustup](https://rustup.rs)).

```bash
cargo install midimap
```

### Prebuilt binaries

Download from [Releases](https://github.com/a-skua/midimap/releases).
Each archive contains both `midimap` and `midimap-gui`.
Builds are provided for:

- macOS (arm64)
- Linux (amd64, arm64)

The macOS archive also contains `midimap-gui.app`, which can be moved to
`/Applications` and launched from Finder. It is ad-hoc signed but not notarized,
so macOS blocks the first launch: allow it in System Settings → Privacy &
Security → **Open Anyway**, or run
`xattr -d com.apple.quarantine midimap-gui.app`.
Launched from Finder, it edits `~/.config/midimap/config.toml`, and `sh`
actions in **Run** get only the system `PATH` (`/usr/bin:/bin:/usr/sbin:/sbin`),
so use absolute paths for other commands.

### From source

```bash
git clone https://github.com/a-skua/midimap
cd midimap
cargo install --path .
```

## Usage

```bash
# List available MIDI input ports
midimap list

# Run with a config file
midimap run                       # ./midimap.toml → ~/.config/midimap/config.toml
midimap run path/to/config.toml   # explicit path

# Print each triggered event (note/cc → action) for debugging
midimap run --debug
```

The config file is resolved in this order:

1. The path passed on the command line (if any)
2. `./midimap.toml` (current directory)
3. `~/.config/midimap/config.toml`

## GUI editor (experimental)

`midimap-gui` shows a piano keyboard for editing note mappings.
It is published to crates.io as a separate crate (same requirements as `midimap`):

```bash
cargo install midimap-gui
midimap-gui                      # edits ~/.config/midimap/config.toml
midimap-gui path/to/config.toml
```

From a checkout, use `cargo run -p midimap-gui [-- path/to/config.toml]`.

- **Click** a key to play it (sine tone through the default audio output)
- **Double-click** a key to edit its mappings (`keys` / `text` / `sh`, optional channel)
- **Keyboard only**: Tab to the keyboard, then arrows select a key
  (←/→ semitone, ↑/↓ octave), Space plays it and Enter (or **Edit…**) edits it.
- **Save** writes the file right away, creating `~/.config/midimap/` if needed.
  Comments and untouched entries are kept as they are, and the file keeps its
  permissions (a new file is created as 0600). If the key's mappings were changed
  in the file since the editor opened, you choose to overwrite them or load the
  file's version.
- In the `keys` field, `+` separates keys; write the plus key itself as `+`
  where a key is expected, e.g. `cmd++` or `ctrl+++a` (= `["ctrl", "+", "a"]`).
- Keys with mappings are highlighted. CC mappings are not editable in the GUI yet.
- **MIDI input**: connects to the port `midimap run` would use (`port` in the
  config, else the first port); pick another one or **Rescan** in the header.
  Keys held on the device light up, select the key and play a tone (**Sound**).
  With **MIDI learn** on, pressing a key on the device opens its editor.
  The GUI can stay connected while `midimap run` is running, but `run` reads
  the config only at startup: restart it after saving.
- **Run**: toggle **▶ Run** to fire mapped actions for MIDI input, like
  `midimap run`, with saved changes applied immediately. Actions are paused
  while an editor is open or MIDI learn is on, and clicking keys on screen
  never runs them. On macOS the app or terminal running `midimap-gui` needs
  the Accessibility permission. Don't use it together with `midimap run`, or
  each action fires twice.
- **Japanese text**: egui's bundled fonts have no CJK glyphs, so a system
  font is loaded as a fallback (Hiragino on macOS; Noto Sans CJK, IPA or
  Takao on Linux, e.g. `sudo apt-get install fonts-noto-cjk`). To use another
  font, set `MIDIMAP_GUI_FONT=/path/to/font.ttf` (`.otf`/`.ttc` also work).

## Configuration

Copy `example.toml` to `midimap.toml` and edit:

```toml
# Optional: match port by name substring (uses first port if omitted)
port = "Arturia"

# Note On → key combo (LilyPond-style note names, scientific octave)
[[map]]
note = "c4"    # middle C (MIDI 60)
keys = ["cmd", "c"]

[[map]]
note = "cis4"  # C#4
keys = ["cmd", "v"]

# CC → key (with optional value threshold)
[[map]]
cc = 64        # sustain pedal
min_value = 64 # trigger on press only
keys = ["space"]

# Channel-specific (1–16; omit to match any channel)
[[map]]
note = "c4"
channel = 2
keys = ["cmd", "shift", "c"]

# Literal text input (any Unicode; use `text` instead of `keys`)
[[map]]
note = "a4"
text = "α"

# Shell command (executed via `sh -c`, non-blocking)
[[map]]
note = "b4"
sh = "say hello"      # macOS; on Linux try e.g. `notify-send hello`
```

Each mapping must specify exactly one of `keys`, `text`, or `sh`:

- `keys` — key combo as an array of modifiers plus a key, e.g. `["cmd", "c"]`
- `text` — type literal text; supports arbitrary Unicode
  (`"α"`, `"∀"`, `"こんにちは"`). Non-ASCII characters only
  work through `text`, not `keys`.
- `sh` — run a shell command via `sh -c`. Spawned on a background
  thread so the MIDI loop stays responsive.

### Note name syntax

Notes follow [LilyPond](https://lilypond.org/)-style spelling with a
scientific-pitch octave number (`c4` = middle C = MIDI 60).

| Form      | Meaning        | Example              |
| --------- | -------------- | -------------------- |
| `c`–`b`   | Natural        | `c4` → 60, `a4` → 69 |
| `…is`     | Sharp (♯)      | `cis4` → 61          |
| `…es`     | Flat (♭)       | `ees4` → 63          |
| `…isis`   | Double sharp   | `cisis4` → 62        |
| `…eses`   | Double flat    | `deses4` → 60        |
| `…<n>`    | Octave (any ℤ) | `c-1` → 0            |

### Key syntax

`keys` is an array of tokens — modifiers first, then the main key:

| Token                               | Key                    |
| ----------------------------------- | ---------------------- |
| `cmd` / `meta`                      | ⌘ Command              |
| `ctrl` / `control`                  | ⌃ Control              |
| `alt` / `option`                    | ⌥ Option               |
| `shift`                             | ⇧ Shift                |
| `f1`–`f12`                          | Function keys          |
| `return` / `enter`                  | Return                 |
| `space`, `tab`, `esc`               | Special keys           |
| `up`, `down`, `left`, `right`       | Arrow keys             |
| `home`, `end`, `pageup`, `pagedown` | Navigation             |
| any single character                | `a`–`z`, `0`–`9`, etc. |

## License

MIT
