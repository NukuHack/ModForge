# Third-party notices

ModForge bundles the following components. Each is used under the terms of its own licence; see the respective project for the full text.

## Native texture library (Rust crates, licences read from `cargo metadata`)

| Crate | Version | Licence |
|---|---|---|
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| autocfg | 1.5.1 | Apache-2.0 OR MIT |
| bcdec_rs | 0.2.1 | MIT |
| bitflags | 2.13.2 | MIT OR Apache-2.0 |
| byteorder | 1.5.1 | Unlicense OR MIT |
| bytes | 1.12.2 | MIT |
| cesu8 | 1.1.0 | Apache-2.0/MIT |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| combine | 4.6.10 | MIT |
| crc32fast | 1.5.6 | MIT OR Apache-2.0 |
| enum-primitive-derive | 0.2.2 | MIT |
| flate2 | 1.1.11 | MIT OR Apache-2.0 |
| jni | 0.21.1 | MIT/Apache-2.0 |
| jni-sys | 0.3.1 | MIT OR Apache-2.0 |
| jni-sys | 0.4.1 | MIT OR Apache-2.0 |
| jni-sys-macros | 0.4.1 | MIT OR Apache-2.0 |
| jpeg-decoder | 0.3.2 | MIT OR Apache-2.0 |
| log | 0.4.35 | MIT OR Apache-2.0 |
| memchr | 2.8.4 | Unlicense OR MIT |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| num-traits | 0.2.19 | MIT OR Apache-2.0 |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 |
| quote | 1.0.47 | MIT OR Apache-2.0 |
| rusty_dds | 0.11.6 | MIT |
| same-file | 1.0.6 | Unlicense/MIT |
| simd-adler32 | 0.3.10 | MIT |
| syn | 1.0.109 | MIT OR Apache-2.0 |
| syn | 2.0.119 | MIT OR Apache-2.0 |
| thiserror | 1.0.69 | MIT OR Apache-2.0 |
| thiserror-impl | 1.0.69 | MIT OR Apache-2.0 |
| tiff | 0.9.1 | MIT |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| walkdir | 2.5.1 | Unlicense/MIT |
| weezl | 0.1.12 | MIT OR Apache-2.0 |
| winapi-util | 0.1.11 | Unlicense OR MIT |
| windows-link | 0.2.1 | MIT OR Apache-2.0 |
| windows-sys | 0.45.0 | MIT OR Apache-2.0 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |
| windows-targets | 0.42.2 | MIT OR Apache-2.0 |
| windows_aarch64_gnullvm | 0.42.2 | MIT OR Apache-2.0 |
| windows_aarch64_msvc | 0.42.2 | MIT OR Apache-2.0 |
| windows_i686_gnu | 0.42.2 | MIT OR Apache-2.0 |
| windows_i686_msvc | 0.42.2 | MIT OR Apache-2.0 |
| windows_x86_64_gnu | 0.42.2 | MIT OR Apache-2.0 |
| windows_x86_64_gnullvm | 0.42.2 | MIT OR Apache-2.0 |
| windows_x86_64_msvc | 0.42.2 | MIT OR Apache-2.0 |
| zlib-rs | 0.6.9 | Zlib |

The BCn codecs come from [`rusty_dds`](https://github.com/Remade-With-Rust/rusty_dds) (MIT).

## Java dependencies

Declared in `pom.xml` (FlatLaf, TwelveMonkeys ImageIO plugins, Apache Commons Compress, junrar, SLF4J, Lombok, JUnit/Mockito for tests). Their licences are published by the respective projects; run `mvn license:add-third-party` (or consult each project) for the exact texts of the versions you ship.
