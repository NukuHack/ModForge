## Which package do I download?

| System | Package |
|---|---|
| Windows 10/11 (Intel/AMD) | `ModForge-<version>-windows-x64.zip` |
| Windows 11 on ARM | `ModForge-<version>-windows-arm64.zip` |
| Linux (x86-64) | `ModForge-<version>-linux-x64.tar.gz` |
| Linux (ARM64) | `ModForge-<version>-linux-arm64.tar.gz` |
| macOS (Apple Silicon) | `ModForge-<version>-macos-arm64.zip` |
| macOS (Intel) | `ModForge-<version>-macos-x64.zip` |

No Java, no runtime to install — ModForge is a single native binary. Unzip anywhere
and start `ModForge` (`ModForge.exe` on Windows, `./ModForge` on Linux,
`ModForge.app` on macOS). The texture converter CLI is built into the same binary
(`ModForge tex …`). `SHA256SUMS.txt` holds the checksums of all packages.

**Linux requirement: glibc 2.35 or newer** (Ubuntu 22.04+, Debian 12+, Fedora 36+,
Arch, …). Check yours with `ldd --version`. If you get
``version `GLIBC_x.xx' not found``, your distro is older than that — do **not** try
to install a newer glibc by hand (it is the core system library; replacing it breaks
the system). Either upgrade the distro, or build from source, which links against
your own glibc.

> The packages are not code-signed, so the first start may show a warning.
> **Windows:** *More info → Run anyway*. **macOS:** right-click → *Open*, or run
> `xattr -dr com.apple.quarantine ModForge.app`.

On first start open **Settings** and select your Kingdom Come: Deliverance II folder
(the one that contains `Data`, `Localization` and `Mods`) — or use **Detect via
Steam**. ModForge tells you if the folder is not valid.

---
