# Notices

## Scope of the licences

The project's translator crates (`crates/dxbc-shader-translator`, `crates/d2r-shader-iridia` and
`tools/iridia-terrain`) are licensed under the GNU Affero General Public License, version 3 or (at your option) any
later version (`LICENSE`). The shared shader-data, wire-contract and cache crates (`crates/d2r-shader` and
`crates/d2r-shader-client`) remain licensed under the MIT licence (`LICENSE-MIT`) and carry no copyleft dependencies.

`dxbc-shader-translator.exe` statically links third-party GPL-3.0-or-later crates (`iridia`, `iridia-dxbc`,
`iridia-interface`, `iridia-ir`, `iridia-passes`, `d3d9-reader`, `dxbc-reader`, `dxcontainer` and
`primase-foundations`; text in `licences/standard-licences/GPL-3.0.txt` and `licences/rust-crate-licenses.txt`).
Section 13 of both the GNU AGPLv3 and the GNU GPLv3 permits combining AGPL-3.0-or-later works with GPL-3.0-or-later
works into a single combined work: the third-party crates remain governed by GPL-3.0-or-later, this project's
translator crates are governed by AGPL-3.0-or-later, and AGPLv3 Section 13 applies to the combined program as a whole
(README "Licence"). Neither licence applies to Diablo II: Resurrected content or to any other proprietary material;
this repository contains none.

## Forked crates

Six crates of the build come from public forks instead of crates.io (`[patch.crates-io]` in `Cargo.toml`); the iridia
fork commit also provides their unchanged dependencies iridia-interface and iridia-passes. Each fork keeps its upstream
history and licence files. The table lists the branch for each fork. `Cargo.toml` pins the exact commit and
`Cargo.lock` records it, so the source of every build is fixed.

| Crates | Version | Declared licence | Fork, branch, commit | Upstream |
| --- | --- | --- | --- | --- |
| iridia, iridia-dxbc, iridia-ir | 0.5.0 | GPL-3.0-or-later | https://github.com/5andr0/iridia `d2r` `703d49f9da1f276868b06e67c7e7ffc4c1ecaabd` | https://github.com/Kalmarv/iridia (release 0.5.0) |
| naga, naga-types | 30.0.1 | MIT OR Apache-2.0 | https://github.com/5andr0/wgpu `archive/d2r-30.0.1` `3860a3c309e1bf0d5e2750df2e00018d006470e8` | https://github.com/gfx-rs/wgpu (naga 30.0.1) |
| primase-naga | 30.0.1 | MIT OR Apache-2.0 | https://github.com/5andr0/primase-naga `d2r` `daf648d48c185bffee2b619637166009022630a2` | https://github.com/Kalmarv/primase-naga (30.0.1) |

What the edits add, in short:

- iridia: precise-arithmetic controls for the DXBC lift (bit-exact copies, shifts and raw loads, `round_ni`, `lt`,
  `movc`, `frc`, `max`, `add_sat`, and a tolerance class for `sincos`, `rsq` and `div`, each checked against its
  documented D3D semantics), vertex interface layout fixes, and test-manifest entries for the upstream tests;
- iridia-dxbc: lift rules for the same instructions and for the D3D NaN tests `eq x, x` / `ne x, x`;
- iridia-ir: a varying-interface flag that lets a provably unused generic vertex input be left out of the entry
  interface;
- naga and primase-naga: correspondence reports for the SPIR-V front and back ends and the compaction pass, an
  arithmetic-control intermediate form with its validation, and the precise-arithmetic controls in the SPIR-V writer.

The forks' own `LICENSE` files and the upstream notices stay unchanged.

## structured-zstd and ruzstd

`crates/d2r-shader-client` calls structured-zstd 0.4.4 (https://github.com/structured-world/structured-zstd) for
Zstandard, licensed under the Apache License, Version 2.0. structured-zstd started from the code base of ruzstd; its
MIT notice is reproduced in `STRUCTURED-ZSTD-NOTICE`.

## Third-party crates

`licences/rust-crates.txt` lists every crate linked into `dxbc-shader-translator.exe` with its declared licence and
source; `licences/rust-crate-licenses.txt` holds the licence texts the crates ship, and `licences/standard-licences/`
the standard texts of crates that ship none.
