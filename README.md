# Diablo II Forever

A Rust engine for Diablo II: Resurrected, being extended to play the Eastern Sun Resurrected (ESR) mod. Work in progress.

This repository holds source code only. It contains no game files, no ESR data and no D2RLoader files. You need your own copy of Diablo II: Resurrected.

## Where the code comes from

The engine is the work of the projects below. The copies here were taken at the listed commits; "Modified" marks those changed for this project in December 2026.

| Folder | Original project | Commit | Modified |
|---|---|---|---|
| `engine/d2-proto` | https://github.com/Nugwa628/d2-proto | `d4c8bb2b92aa` | yes |
| `engine/d2-server` | https://github.com/Nugwa628/d2-server | `14d3981eddde` | yes |
| `engine/d2-gateway` | https://github.com/Nugwa628/d2-gateway | `29b178fd4be3` | yes |
| `engine/d2r-client` | https://github.com/Nugwa628/d2r-client | `9c737574f26c` | yes |
| `engine/d2r-engine` | https://github.com/Nugwa628/d2r-engine | `b2b4d4f9197a` | yes |
| `engine/casc-reader-rs` | https://github.com/5andr0/casc-reader-rs | `a8a694f8b15a` | yes |
| `engine/dxbc-shader-translator` | https://github.com/5andr0/dxbc-shader-translator | `0c8ffd5d1e5c` | no |

`d2r-engine` also uses [SPIRV-Headers](https://github.com/KhronosGroup/SPIRV-Headers) at commit `6efe5ae6b7c6` as a submodule in `support/shader-compiler/upstream/SPIRV-Headers`. It is not copied here.

`tools` and `loadtest` were written for this project. Some of the scripts still contain paths of the PC they were written on.

## Licence

GNU Affero General Public License, version 3 or later: see [LICENSE](LICENSE). Some parts have their own licence, such as the MIT licence of `casc-reader-rs`. The `LICENSE` and `NOTICE` files in each folder apply to that folder.

This is a fan project. It is not affiliated with or endorsed by Blizzard Entertainment.
