# Security and privacy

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

## Privacy / network surface

No telemetry, no accounts, no tracking. Two optional network calls, both
behind the default-on `update-check` cargo feature
(`--no-default-features` removes both and the TLS stack entirely):

1. Update check against the GitHub releases API for this repository —
   notify only, never downloads or installs; turn it off in **Settings**,
   with `enabled=false` in `update-check.properties`, or with
   `MODFORGE_NO_UPDATE_CHECK=1`. The release URL is only trusted if it is
   on this repository.
2. Steam Workshop title lookup for the conflict checker — cached locally,
   so each title is fetched at most once.

Everything else (game folder, mods, settings, log) stays on your machine;
the log file is only ever shared if you attach it to a bug report yourself.
