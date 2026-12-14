# CLAUDE.md

This file guides Claude Code (claude.ai/code) when it works in this repository.

## What this is

shell42 is a native Hyprland desktop shell. It is a single Rust process that renders in software
(tiny-skia and cosmic-text) onto wlr-layer-shell surfaces. It replaces the Quickshell/QML version in
`~/.config/shell42`, which still holds the old QML and shares the config dir.

## Commands

```sh
cargo build                          # optimised, no debug info (debug builds are disabled in Cargo.toml)
cargo build --release                # fat LTO, stripped; use this to judge speed and size
cargo clippy --all-targets -- -D warnings
cargo test
cargo run -- daemon                  # second instance refuses to start (single-instance check)
target/release/shell42 msg <cmd>     # control socket, see README "Control"
target/release/shell42 default-config > dist/config.example.toml   # after changing any default
```

Add dependencies with `cargo add` (latest version) and commit `Cargo.lock`.

**Testing UI changes by hand:**
- Run a test instance against a scratch config: `XDG_CONFIG_HOME=<dir> target/release/shell42`.
  Symlink `gtk-3.0` and `hypr` into `<dir>` so the icon theme and hyprpaper lookups still work.
  Stop the real instance first (`shell42 msg quit`).
- Open things with `shell42 msg …`, drive the keyboard with `wtype -k …`, and take screenshots with
  `grim -o <output>`.
- Dialogs open on the **focused** output, which can change while you test. Find the output with
  `hyprctl layers -j` (namespaces are `shell42-*`).
- Notification server tests run under a private bus: `dbus-run-session`.

## Architecture

| Crate | Contents |
|---|---|
| `shell42` | `app.rs` (`ShellApp`, all UI state, msg commands, popup actions), `bar.rs`, `popup/` (one module per family; `content.rs` holds most popups, `picker.rs` launcher/clipboard/pass, `prefs.rs` settings dialog, `ui.rs` immediate-mode widgets), `notifications.rs`, `osd.rs`, `switcher.rs`, `overview.rs`, `control.rs` (unix socket), `rearrange.rs` |
| `ui` | Wayland host: `Shell<A: App>` owns surfaces, input, frame callbacks and shm pools. `canvas.rs` (tiny-skia paint), `text.rs` (shaped-text cache), `image.rs`/`icon.rs`, `hyprland.rs` (global shortcuts and toplevel export) |
| `hypr` | IPC: `.socket.sock` requests, `.socket2.sock` events, `lua_str` escaping, `j/` models |
| `services` | One module per machine-global source (NetworkManager, the NM secret agent, BlueZ, UPower, power profiles, PipeWire, SNI tray, notifications server, Claude usage, smetrics, Logi HID++, procfs/sysfs, clipboard, pass, desktop entries, labels). `runtime.rs` runs a tokio runtime, supervises the services and sends `Update`s to the UI. |
| `config` | serde schema with a default for every field, `watch` (debounced reload), `edit` (`toml_edit` write-back plus `get` by dotted path), `migrate` (QML `panel-settings.json`) |

**Threading:**
- The main thread runs a calloop loop that owns Wayland and all UI state.
- Services run on a tokio runtime; PipeWire runs on its own thread.
- Everything reaches the UI as messages; the UI calls back into services through `Services` methods.
- Machine-global state exists **once**. Never keep per-monitor copies; the QML version duplicated it per screen.

**Rendering:**
- Painting happens only on demand: call `Ctx::redraw`, which is throttled by frame callbacks.
- `ctx.animate(surface, dur)` keeps frames coming while an animation runs.
- Popups:
  - Each popup is its own Overlay layer surface. Its content is built immediate-mode into `Op`s and `Hit`s by `popup::rebuild`, then replayed in `paint`.
  - Bar popups are folders: the bar element they came from (`TabSrc`, via `bar::Hit::item`) rides on the popup as a tab, painted live by `bar::paint_tab`. While it travels, the bar paints the element lifted by `Join::rise`, and the popup surface takes over at the bar's edge (`popup::folder` holds the geometry). Inside the bar, the bar paints the popup's background (`Join::fill`) behind its items, so the popup slides out from behind them. Popups without a visible element just slide. Dialogs (`is_dialog`) are centred and take the keyboard exclusively.
  - A shield surface closes the popup on outside clicks. It is a 1×1 buffer stretched by `wp_viewport` (`LayerSpec::solid`); a full-size transparent buffer cost ~15 MB.
  - Only one popup is open at a time, on any output.

## Conventions

- Keep comments concise. Each module has a short `//!` header saying what it is for.
- Clippy must be clean with `-D warnings`. Put unit tests next to the pure logic (parsers, layout math, Lua building, HID++ framing).
- **Settings dialog:**
  - Its fields are a schema in `popup/prefs.rs`. A new config key goes into `config/src/lib.rs` (with a default) and, if it should be user-facing, into a `TABS` entry. `schema_keys_exist` checks the paths.
  - `edit::set` refuses edits that would not load, and the dialog applies a write at once through `reload`.
- **Example config:** `dist/config.example.toml` must equal `shell42 default-config`; a test enforces it.
- **Bar items:**
  - Items are keys in `bar.items`. The settings cog is always appended and cannot be hidden.
  - Add a new item to `config::DEFAULT_ITEMS`, `popup::content::ITEM_LABELS` and the `bar.rs` match.
- Commits go per milestone or feature, on stacked branches. Rebase; never merge.

## Gotchas

**Hyprland IPC (0.57, Lua config):**
- `dispatch <lua expr>` runs a dispatcher and `eval <lua>` runs statements. Both reply only `ok`/`error: …`, never a value.
- `keyword` is rejected under Lua configs.
- Every string goes through `hypr::lua_str`.
- Logging out is `hl.dsp.exit()`.

**Windows:**
- Addresses keep their `0x` prefix. Select a window with `window = "address:0x…"`.
- The toplevel-export handle is the address's low 32 bits.
- Export works for windows on hidden workspaces too.
- Frames arrive full size (~13.5 MB each), so downscale them before caching. At most two captures run at once, and the pool is dropped when idle.
- `malloc_trim(0)` after closing the overview and switcher gives back ~70 MB.

**Monitors:**
- `hl.monitor{}` **merges** into the existing rule. Pass only `output` plus the field you change (`scale` or `disabled`); passing mode or position throws away the user's `monitors.lua` rule.
- Scale is stepped in 120ths and the candidates are **filtered, not clamped**. `n/120` is valid only if 60 ≤ n ≤ 360 and `n` divides both `w*120` and `h*120` (`content::step_scale`). Hyprland rejects any other scale.

**Global shortcuts:**
- Registering the same id twice is a fatal protocol error (`already_taken`). The single-instance ping in `main.rs` exists for that reason.
- Binds use `hl.dsp.global("shell42:<id>")`.

**HID++ (Logi Bolt, `services/logi.rs`):**
- Send one `write` per report, exactly 7 bytes (0x10) or 20 bytes (0x11). A fragment or an over-long report stalls the receiver until it is re-plugged.
- Replies interleave with notifications. Match device index, feature index and function/software id.
- A sleeping device doesn't answer. Keep its last reading and mark it offline.
- Access to the node needs the udev rule, which applies to interface 02 only.

**Throughput** sums **physical** devices only, i.e. those with a `device` link under `/sys/block` and `/sys/class/net`. Otherwise partitions, Docker bridges, veth pairs and VPN tunnels count the same bytes two or three times.

**Secrets:**
- Never put them in argv or logs.
- The NM secret agent keeps typed secrets in `Zeroizing` and checks that callers are NM's unique name.
- `pass` passwords reach `wtype -` and `wl-copy` over stdin.
- The notification history file is 0600.

**Notifications:**
- The daemon requests the name with ReplaceExisting|AllowReplacement and queues behind mako.
- Our own alerts use ids ≥ `INTERNAL_BASE` and never go out over D-Bus.
- Restored history is remapped into that range, so ids can't collide after a restart.

**Config:**
- f32 fields serialize cleanly through `toml` (0.85 stays 0.85).
- The settings dialog rounds floats to the field's step before writing them.
- A reload that changes bar geometry recreates the bars. The open popup's `bar` id is re-pointed to the new surface.

**Startup:**
- `main` blocks SIGTERM/SIGINT/SIGHUP before any thread exists; a `sigwait` thread turns them into `msg quit`.
- Spawn threads only after `route_signals()`, or a thread may still have the signals unblocked and die from them.
