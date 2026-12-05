# Performance

Measured on 3 outputs (2× 2560x1440, 1× 3072x1920), release build, all default bar items.

| Milestone | RSS | Idle CPU | Notes |
|---|---|---|---|
| QML baseline | ~6 × 180 MB | — | 6 `qs` processes |
| M0 | 23.6 MB | 0 % | static bar, no services |
| M1 | 39.4 MB | 0.43 % | all bar items + services; CPU graph repaints 1/s on every bar |
| M2 | 41.0 MB | 0.50 % | + popups, Logi Bolt poll; CPU popup open: 42.4 MB, 0.85 % |
| M3 | 41.8 MB | 0.53 % | + Wi-Fi APs, secret agent, BlueZ, idle inhibit; network popup open (AP watch): 42.3 MB, 0.53 % |
| M4 | 43.7 MB | 0.76–0.96 % | + OSD, launcher, clipboard, passmenu; launcher open 46.0 MB, back to 44.6 MB after close. CPU measured while a terminal title kept changing (Hyprland title events → bar resync) |
| M5 | 44.2 MB | 0.93 % | + notification server, popups, center, history; same busy-terminal caveat as M4 |
| M6 | 44.0 MB | ~0.9 % | + switcher, overview. Overview open (3 full-screen layers + thumbnails) 124 MB; 55 MB after close (cached thumbnails + wallpaper) |
| M7 | 45.0 MB | 0.73 % | settings dialog open 47.2 MB, back to 45.0 MB on close |

Idle CPU = `/proc/<pid>/stat` utime+stime delta over 30 s.
Most of the M1 idle cost is the 1 s CPU graph repaint; `cpu.fast_ms` trades it off.

Popup shields/backdrops use a 1×1 buffer stretched by `wp_viewport` (`LayerSpec::solid`);
a full-output transparent buffer cost ~15 MB per open popup.
AP signals (strength, scan results) are ignored unless the network popup watches them.

Captures run two at a time (each holds a full-size frame) and the capture pool plus
glibc free chunks are released (`malloc_trim`) when the switcher/overview closes.
