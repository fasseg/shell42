-- shell42 binds for hyprland.lua (Hyprland 0.57 Lua config). Copy what you need.
local mainMod = "SUPER"

-- Start: inside the existing exec-once block, after the
-- `dbus-update-activation-environment --systemd WAYLAND_DISPLAY … HYPRLAND_INSTANCE_SIGNATURE` line.
-- Either through the user unit (restarts on crash; `systemctl --user enable shell42` first) …
--   hl.exec_cmd("systemctl --user start shell42.service")
-- … or directly:
--   hl.exec_cmd("shell42")
-- shell42 replaces the qs -p panel/volume/workspace-switcher/passmenu/overview lines, and
-- mako (it queues for the notification name until mako exits). tasks.qml has no successor.

-- Pickers (global shortcuts registered by the shell42 daemon)
hl.bind("ALT + Space",       hl.dsp.global("shell42:launcher"))
hl.bind(mainMod .. " + Q",   hl.dsp.global("shell42:clipboard"))
hl.bind(mainMod .. " + W",   hl.dsp.global("shell42:passmenu"))

-- Volume keys may stay on wpctl: the OSD follows PipeWire changes by itself.

-- Brightness through logind (no brightnessctl needed); shows the OSD
hl.bind("XF86MonBrightnessUp",   hl.dsp.exec_cmd("shell42 msg brightness up"),   { locked = true, repeating = true })
hl.bind("XF86MonBrightnessDown", hl.dsp.exec_cmd("shell42 msg brightness down"), { locked = true, repeating = true })

-- Caps lock OSD: must not swallow the key (option name unverified on 0.57)
hl.bind("Caps_Lock", hl.dsp.exec_cmd("shell42 msg osd capslock"), { non_consuming = true })

-- Workspace switcher: only ALT+Tab is needed; shell42 grabs the keyboard and switches on
-- Alt release (Shift+Tab / arrows go back, Esc cancels).
hl.bind("ALT + Tab", hl.dsp.global("shell42:switcher"))

-- Overview: all outputs at once; click a window or workspace, Esc or click outside to close
hl.bind(mainMod .. " + mouse:274", hl.dsp.global("shell42:overview"))
hl.bind(mainMod .. " + Tab",       hl.dsp.global("shell42:overview"))
