# Security Policy

## Supported versions

Only the [latest release](https://github.com/NukuHack/ModForge/releases/latest)
is supported. Security fixes land in a new release rather than as patches to
older versions, so please update before reporting — the issue may already be
fixed.

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub's
[private vulnerability reporting](https://github.com/NukuHack/ModForge/security/advisories/new)
(Security tab → "Report a vulnerability") instead of opening a public issue.
Include the ModForge version, your OS, and steps to reproduce — ideally with
a minimal mod/archive/game file that triggers it, if you can share one safely.

## Trust model

ModForge treats everything it opens as untrusted input: downloaded mod
archives (`.zip`/`.7z`/`.rar`/`.tar`/`.tar.gz`), `.pak` files, game data,
and files inside mod folders (including bookkeeping files a downloaded mod
could have crafted). Archive extraction is guarded against path traversal
(zip-slip) and decompression bombs, and ModForge never executes code from a
mod or archive it installs.

The update check is notify-only: it asks GitHub whether a newer release
exists and shows a notice. It never downloads or installs anything by
itself, and it can be turned off with `enabled=false` in
`update-check.properties` or `MODFORGE_NO_UPDATE_CHECK=1`.
