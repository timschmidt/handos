# Status

Newest first. Each entry says what was done, how it was checked, and what is still open.

## 2026-12-24

- **0.6 Map tool: first version works.** `cargo xtask maps` builds, inspects, searches and draws `.hmap` files. Checked on the Geofabrik extracts of Liechtenstein (3.5 MB in, 1.3 MB out, 0.3 s) and the District of Columbia (21 MB in, 7.6 MB out, 2 s), by eye at zooms 10 to 17. Open points are in `MAP-FORMAT.md`.
- **0.1 Repository.** Workspace, gate, licences, plan, design packet. The `uc8253` display driver was copied in from its own project at `8ba4340`: commit `ba65bf0` plus unfinished grey-image speed work. Its host tests pass; that last part has not run on a panel.
- **Design packet.** 52 screens, sheets, icons, mark, tokens. Not yet seen on the panel.
