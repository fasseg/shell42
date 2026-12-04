# M0 spikes

Hyprland 0.57.2, Rust 1.100, 2026-12-04.

## Hyprland IPC wire format — PASS
- Request socket `$XDG_RUNTIME_DIR/hypr/$HIS/.socket.sock`, one request per connection, raw text (no `hyprctl` framing needed).
- `dispatch <lua expr>` runs a dispatcher, e.g. `dispatch hl.dsp.focus({ workspace = 3 })` → `ok`.
- `eval <lua>` runs statements; several `;`-separated statements are fine. Replies only `ok`/`error: …`, **never a return value** (to read Lua state, write to a file from Lua).
- Errors come back as `error: [string "return …"]:1: …` — anything not `ok` is an error.
- `j/<query>` JSON queries still work (`monitors all`, `clients`, `workspaces`, `activeworkspace`, `workspacerules`).
- Dispatchers available (`hl.dsp`): `cursor{}, dpms, event, exec_cmd, exec_raw, exit, focus, force_idle, force_renderer_reload, global, group{}, layout, no_op, pass, release_input_capture, reload_config, send_key_state, send_shortcut, submap, window{}, workspace{}`.
  - `hl.dsp.window`: `alter_zorder, bring_to_top, center, clear_tags, close, cycle_next, deny_from_group, drag, float, fullscreen, fullscreen_state, kill, move, pin, pseudo, resize, set_prop, signal, swap, tag, toggle_swallow`.
  - Logout = `hl.dsp.exit()` (the QML `hyprctl dispatch exit` is legacy and broken).
- `hl` also exposes `get_windows`, `get_workspaces`, `get_monitors`, `on`, `timer`, `bind`/`unbind`, `notification{}`.

## Globals advertised — PASS
`hyprland_toplevel_export_manager_v1` v2, `ext_image_copy_capture_manager_v1`, `ext_foreign_toplevel_image_capture_source_manager_v1`, `ext_foreign_toplevel_list_v1`, `zwlr_foreign_toplevel_manager_v1` v3, `hyprland_global_shortcuts_manager_v1`, `wp_fractional_scale_manager_v1`, `wp_viewporter`, `zwp_idle_inhibit_manager_v1`, `zwp_virtual_keyboard_manager_v1`. wl_shm offers `AB24` (Abgr8888 = tiny-skia byte order, no swizzle).

## Rendering cost — PASS
Release build, 3 outputs (2560×1440, 1920×1080, 3072×1920 @ 1.333), clock with seconds (3 full bar repaints/s):
- VmRSS 23.6 MB (RssAnon 2.3 MB, RssFile 19.4 MB — fonts and libs), binary 5.6 MB.
- 0 CPU ticks over 10 s.

## Pending
- `hyprland_toplevel_export_v1`: capture one window frame into a pixmap (M6 risk).
- `hyprland_global_shortcuts_v1`: register `shell42:*` and trigger from a `global` bind.
