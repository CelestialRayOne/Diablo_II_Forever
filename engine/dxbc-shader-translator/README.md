# dxbc-shader-translator

`dxbc-shader-translator` is a shader translation service. It takes compiled Direct3D shader bytecode (DXBC) and
translates it to WGSL and SPIR-V for a wgpu renderer. The work is done by the
[iridia](https://crates.io/crates/iridia) crates (DXBC lifting) and naga (WGSL / SPIR-V output). The crates in this
repository prepare the inputs for those crates, check the results, and answer the renderer's requests.

The program runs as a separate process. A renderer starts it, writes a request file into a cache folder and reads the
result file back (or keeps one worker process per cache and talks to it over stdin/stdout with `serve`). The renderer
does not link this program.

The program contains no game data: no shader bytecode, no translated shader text and no tables copied from game files.
Every shader it translates comes from the player's own game installation at run time, passed in by the renderer.
Diablo II: Resurrected is a trademark of Blizzard Entertainment, Inc. This project is not affiliated with or endorsed by
Blizzard Entertainment.

## Usage

```
dxbc-shader-translator run <cache root> <request.req.json>   translate one request, write its result next to it
dxbc-shader-translator serve   a worker process: requests on stdin, results on stdout
dxbc-shader-translator warm <cache root> [--until-stdin-closes]   translate every logged request that has no result yet
                                                                 (with the flag: exit as soon as stdin closes)
dxbc-shader-translator verify <cache root>   run every cached request again and compare the results byte for byte
dxbc-shader-translator cache-id | identity   print the cache id / the program identity
```

Results are cached under `<cache root>/t-<cache id>/`. The cache id is a hash of everything that decides the output:
the source files of every path crate in the build, the locked versions of every registry crate, the toolchain and the
target settings.

## Repository layout

| Path | Contents |
|---|---|
| `crates/dxbc-shader-translator` | the program (`src/main.rs`); `build.rs` computes the build part of the cache id |
| `crates/d2r-shader`, `crates/d2r-shader-client` | shader data definitions, request and result forms, the result cache |
| `crates/d2r-shader-iridia`, `tools/iridia-terrain` | the crates that drive iridia and naga |
| `SOURCE.json` | the source revision of the package files (see "Source") |
| `Cargo.toml`, `Cargo.lock`, `.cargo/config.toml`, `rust-toolchain.toml` | workspace, locked versions, build flags, toolchain |
| `LICENSE`, `LICENSE-MIT`, `NOTICES.md`, `STRUCTURED-ZSTD-NOTICE`, `licences/` | licence texts, notices and the licences of the linked crates |

## Build

Windows x64 with the MSVC build tools, Git and the Rust toolchain named in `rust-toolchain.toml` (rustup installs it
automatically):

```
cargo build --locked --release -p dxbc-shader-translator
```

The program is `target/x86_64-pc-windows-msvc/release/dxbc-shader-translator.exe`. Cargo fetches the forked iridia,
naga and primase-naga crates from the public fork commits pinned in `Cargo.toml` (`[patch.crates-io]`, see
`NOTICES.md`) and every other crate from crates.io at the versions in `Cargo.lock`. The playtest distribution is built
exactly this way (`--release`, target `x86_64-pc-windows-msvc`).

## Source

The crates are developed together with [d2r-engine](https://github.com/5andr0/d2r-engine) and exported here for every distributed
build. `SOURCE.json` names the source revision, the git tree of each package directory at that revision and the
exported files. The export contains every file the translator build compiles, byte for byte; only each package
`Cargo.toml` differs (its licence line, and no default features: the defaults name renderer-only modules that are not
part of this repository). Tests and the renderer's in-process modules are not exported. Each distribution names the
commit of this repository its translator was built from.

## Licence

The project's translator crates (`crates/dxbc-shader-translator`, `crates/d2r-shader-iridia` and
`tools/iridia-terrain`) are licensed under the GNU Affero General Public License, version 3 or (at your option) any
later version (`LICENSE`). The shared shader-data and client crates (`crates/d2r-shader` and `crates/d2r-shader-client`)
remain licensed under the MIT licence (`LICENSE-MIT`) and carry no copyleft dependencies.

The compiled `dxbc-shader-translator.exe` binary statically links third-party `GPL-3.0-or-later` crates (`iridia`,
`Kalmarv/dx` and `primase-foundations`; text in `licences/standard-licences/GPL-3.0.txt`). Section 13 of both the GNU
AGPLv3 and the GNU GPLv3 permits combining `AGPL-3.0-or-later` code with `GPL-3.0-or-later` code into a single combined
work: those third-party crates remain governed by `GPL-3.0-or-later`, this project's translator crates are governed by
`AGPL-3.0-or-later`, and AGPLv3 Section 13 applies to the combined program as a whole. Third-party crates keep their
own licences: `licences/rust-crates.txt` lists every linked crate with its licence; `licences/rust-crate-licenses.txt`
and `licences/standard-licences/` hold the texts. `NOTICES.md` describes the forked crates.
