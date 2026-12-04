# Performance

Measured on 3 outputs (2× 2560x1440, 1× 3072x1920), release build, all default bar items.

| Milestone | RSS | Idle CPU | Notes |
|---|---|---|---|
| QML baseline | ~6 × 180 MB | — | 6 `qs` processes |
| M0 | 23.6 MB | 0 % | static bar, no services |
| M1 | 39.4 MB | 0.43 % | all bar items + services; CPU graph repaints 1/s on every bar |

Idle CPU = `/proc/<pid>/stat` utime+stime delta over 30 s.
Most of the M1 idle cost is the 1 s CPU graph repaint; `cpu.fast_ms` trades it off.
