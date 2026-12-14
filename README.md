# shell42

A native desktop shell for Hyprland (0.55+, Lua config). It is one Rust process, software-rendered
with tiny-skia and cosmic-text on wlr-layer-shell surfaces. It is the successor of the Quickshell/QML
shell42.

- **Bar** per output with these items: app menu, workspace, per-window buttons, tray, CPU,
  temperature, Claude usage, volume, network, Bluetooth, battery, TLP power profile, server metrics,
  notifications, keep awake, clock, workspace menu, displays, power and settings.
- **Popups** for every bar item, with keyboard navigation (Tab, arrows, Enter, Esc).
- **Network:** NetworkManager Wi-Fi scan and join. Its own secret agent handles VPN and
  Wi-Fi passwords, so no passwords end up in argv or files.
- **OSD** for volume, mic, brightness and caps lock.
- **Pickers:** an app launcher, a clipboard history picker (cliphist) and a password picker
  (pass + wtype; the password goes over stdin, never argv).
- **Notification server** (spec 1.2): popups, a notification center with history,
  do-not-disturb, and low-battery and high-temperature alerts.
- **Alt+Tab switcher** (a cover-flow of workspaces) and a **workspace overview** with live window
  previews.
- **Settings dialog** that writes `config.toml` in place, keeping your comments.

## Build

```sh
cargo build --release          # target/release/shell42
cargo test
```

Arch package from the working tree:

```sh
cd packaging/arch && makepkg -si
```

The package installs:

| What | Where |
|---|---|
| binary | `/usr/bin/shell42` |
| systemd user unit | `/usr/lib/systemd/user/shell42.service` |
| udev rule (Logi Bolt batteries) | `/usr/lib/udev/rules.d/70-shell42-logitech.rules` |
| bind snippet and example config | `/usr/share/shell42/` |

## Run

Start it from `hyprland.lua` after the environment export (see `dist/hypr/shell42.lua`):

```lua
hl.exec_cmd("dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP HYPRLAND_INSTANCE_SIGNATURE")
hl.exec_cmd("systemctl --user start shell42.service")   -- or: hl.exec_cmd("shell42")
```

Only one instance runs at a time; a second one exits. SIGTERM and SIGINT shut it down
cleanly.

**Notifications:** shell42 asks for `org.freedesktop.Notifications` and waits in the queue while
another daemon owns the name. Stop mako (or dunst) for it to take over. If mako is started by
D-Bus activation, uninstall it or mask it, e.g.
`ln -s /dev/null ~/.local/share/dbus-1/services/fr.emersion.mako.service`.

**TLP:** the `tlp` item shows the profile from `/run/tlp` and hides itself until TLP has run.
Its popup changes the profile, switching and charging through `pkexec tlp …`, so a polkit agent must
be running.

**Logi Bolt batteries** need the udev rule. Re-plug the receiver or run
`sudo udevadm trigger -s hidraw` after installing it.

## Binds

These global shortcuts are registered as `shell42:<id>`. Bind them in `hyprland.lua`:

| id | bind (suggested) | what |
|---|---|---|
| `launcher` | `ALT + Space` | application launcher |
| `clipboard` | `SUPER + Q` | clipboard history |
| `passmenu` | `SUPER + W` | password picker |
| `switcher` | `ALT + Tab` | workspace switcher. Release Alt to switch, Esc cancels. |
| `overview` | `SUPER + Tab`, `SUPER + mouse:274` | workspace overview |
| `notifications` | — | notification center |

```lua
hl.bind("ALT + Tab", hl.dsp.global("shell42:switcher"))
```

## Control

`shell42 msg <command>` talks to the running shell over `$XDG_RUNTIME_DIR/shell42.sock`.

| Command | What it does |
|---|---|
| `reload` | re-read `config.toml` (this also happens automatically when the file changes) |
| `quit` | stop the shell |
| `launcher`, `passmenu`, `clipboard` | toggle that picker |
| `settings` | toggle the settings dialog |
| `themes` | list the built-in and installed themes |
| `theme [<name>]` | print the current theme, or switch to `<name>` (this clears colour overrides) |
| `clipboard wipe` | clear the clipboard history |
| `osd volume\|mic\|brightness\|capslock` | show that OSD |
| `brightness up\|down\|<percent>` | set brightness through logind (no root) and show the OSD |
| `notifications` | toggle the notification center |
| `dnd [on\|off\|toggle]` | do not disturb |
| `notify-clear` | clear all notifications |
| `idle [on\|off\|toggle]` | keep awake (idle inhibitor) |
| `overview` | toggle the workspace overview |
| `switcher` | open the switcher without Alt-release handling: Enter switches, Esc cancels |
| `popup <name>` | open a popup at its bar pill |
| `popup close` | close the open popup |
| `ping` | check that the shell is running |

Names for `popup <name>`: `app_menu`, `app_list`, `workspaces`, `cpu`, `temperature`, `claude`,
`volume`, `network`, `battery`, `smetrics`, `calendar`, `displays`, `power`, `settings`, `prefs`,
`bluetooth`, `idle`, `tlp`, `launcher`, `clipboard`, `passmenu`, `notifications`, `logout`, `reboot`,
`poweroff`.

## Configuration

Settings live in `~/.config/shell42/config.toml`.

- Every key is optional. `shell42 default-config` prints all keys with their defaults; the same
  content is in `dist/config.example.toml`.
- Changes apply as soon as the file is saved.
- An invalid file is rejected: the previous config stays in use and you get a notification.
- The settings dialog (the bar cog → *All settings…*) edits the same file in place.

### Themes

`theme.name` picks the palette. These themes are built in: `default`, `tokyo-night`,
`catppuccin-mocha`, `gruvbox-dark`, `nord`, `dracula`, `rose-pine`, `everforest` and
`solarized-dark`. Colour keys set under `[theme]` override the chosen theme. Picking a theme in the
settings dialog (*Themes* tab) or with `shell42 msg theme <name>` removes those overrides.

To install a theme, drop `<name>.toml` into `~/.config/shell42/themes/`,
`~/.local/share/shell42/themes/` or `/usr/share/shell42/themes/` (packages). Earlier directories
win, and a file shadows a built-in theme with the same name. The file holds the same keys as
`[theme]`, all optional, and can start from a built-in theme:

```toml
inherits = "nord"
accent = "#b48ead"
radius = 6.0
```

Edits to a theme file are not watched; run `shell42 msg reload` to apply them.

Other files:

| File | Contents |
|---|---|
| `~/.config/shell42/labels.toml` | window button labels (right-click a window button → rename) |
| `~/.cache/shell42/notifications.json` | notification history (mode 0600) |
| `~/.local/state/shell42/recent-apps` | launcher recents |

### Migrating from the QML shell

On the first start without a `config.toml`, shell42 imports the bar items you had hidden in
`panel-settings.json` and the window labels from `window-button-labels.json`. The old files
are left untouched.

These QML features are gone:

- weather and rain radar
- the tasks panel

## Layout

| Path | Contents |
|---|---|
| `crates/shell42` | daemon and `msg` client: bar, popups, overlays, app state |
| `crates/ui` | layer-shell host: surfaces, input, text, images, Hyprland protocols |
| `crates/hypr` | Hyprland IPC (requests, events, Lua escaping) |
| `crates/services` | D-Bus, PipeWire, procfs and HID++ services, one module each |
| `crates/config` | config schema, defaults, hot reload, `toml_edit` write-back, migration |
| `dist/` | bind snippet, systemd unit, udev rule, example config |
| `docs/` | M0 spike results (`spikes.md`), memory and CPU per milestone (`perf.md`) |

## License

GPL-3.0-or-later, see `LICENSE`.
