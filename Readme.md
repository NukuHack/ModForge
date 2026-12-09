# ModForge

A Java desktop tool for *Kingdom Come: Deliverance 2* modders: read, edit and export the game's XML data
(items, localisation, Storm files, …) into ready-to-use mods, plus a texture converter.

This is a Java/Swing rework of [Destuur/ModForge](https://github.com/Destuur/ModForge) (C#) with the texture
exporter from [Kamzik123/KCDTextureExporter](https://github.com/Kamzik123/KCDTextureExporter) built in.
Please endorse the originals.

## Features
- Import, edit and create game data, localisations and Storm files
- Mod management with generated folder structure and manifest
- Export mods as a folder with `.pak` files; import mods from folders
- Game-engine config editing
- **Texture converter**: KCD split textures (`x.dds`, `x.dds.1…N`, `x.dds.a`) → TIFF or one complete DDS
  (normal-map Z reconstruction, gloss/alpha merge or separate gloss map, ID maps kept bit-exact)
- Mod loadouts for 5 save files, written to `mod_order.txt`
- Install mods from `.zip/.tar/.gz/.7z/.rar` (button or drag & drop)
- Item check against the game's own `item.xsd` before export, mod-id rule, recoverable mod deletion (Trash), "Henry's starting inventory"
- Mod conflict checker: finds files shipped by several mods (Mods folder + Steam Workshop), with whitelist and export
- Icon preview / DDS import (BC1/BC3/BC5/BC7/RGBA8 encode, any BCn decode)

## Architecture

```
Java 21 / Swing UI + XML/PAK logic      src/main/java
        │  JNI (byte[] / String only)
        ▼
native/  modforge-tex  (Rust cdylib)    KCD split-DDS loader, TIFF export, JNI glue
        │
        ▼
rusty_dds (pure Rust, MIT)              all BCn decode / encode
```

The native library has **no C/C++ dependencies**, so it cross-compiles trivially; the JVM never parses
textures itself. Errors (including panics) are turned into `IOException`s instead of crashing the JVM.

## Build

```sh
# 1. native library (Rust ≥ 1.85)
cd native && cargo test --release && cargo build --release
# 2. run / test the Java side, pointing at the library
mvn -Dmodforge.tex.lib=$PWD/native/target/release/libmodforge_tex.so test
```

For a distributable jar, put one library per platform in `native/dist/<os>-<arch>/`
(`linux-x86_64/libmodforge_tex.so`, `windows-x86_64/modforge_tex.dll`, `macos-aarch64/libmodforge_tex.dylib`, …)
before `mvn package`; the GitHub workflow `.github/workflows/build.yml` does this for all six targets.
The jar extracts the matching library at start-up.

## Feature parity
See [docs/PARITY.md](docs/PARITY.md) for a feature-by-feature comparison with both C# projects and what is verified.

## Known behaviour notes
- Normal maps (BC5) are exported as 32-bit float TIFF with the reference exporter's channel order and
  2.2 packing, to stay compatible with existing workflows.
- `src/main/resources/local.zip` is the bundled localisation fallback loaded by `LocalService`.
- `docs/sample-data/` holds sample files for future parsers; see `docs/ROADMAP.md`.

## License
MIT, see [Licence](Licence). rusty_dds is MIT too.
