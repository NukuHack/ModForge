#!/usr/bin/env python3
"""Census every sound-ish file in a KCD2 install (or mod folder).

ModForge's Audio kind lists only playable .ogg/.wav; inventory
counts .bank/.fsb/.mp3/.flac as audio too, and FMOD events like
UiSound ui_inv_item_weapon_shield live inside .bank files, not
as loose entries. This script answers "where do sounds actually
live" from pak central directories only (no decompression):

  * extension census for audio-ish extensions, split by
    top-level folder (Data, Localization, ...)
  * every pak containing .bank/.fsb/.wem entries, with counts
  * entries whose inner path contains a search term

  python3 scripts/sound-census.py ~/Games/KCD2
  python3 scripts/sound-census.py ~/Games/KCD2 ui_inv_item_weapon_shield
  python3 scripts/sound-census.py ~/Games/KCD2/Mods/automatic_greetings ogg

The search term matches inner paths only; an FMOD event name
inside a .bank will not match (that absence is itself the
answer for UiSound-style references).
"""
import collections
import os
import sys
import zipfile

AUDIO_EXTS = {".ogg", ".wav", ".bank", ".fsb", ".mp3", ".flac", ".wem", ".bnk"}


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    root = sys.argv[1]
    needle = sys.argv[2].lower() if len(sys.argv) > 2 else None
    census = collections.Counter()
    bank_paks = collections.Counter()
    matches = []
    paks = 0
    for dirpath, _dirs, files in os.walk(root):
        for name in files:
            path = os.path.join(dirpath, name)
            rel = os.path.relpath(path, root)
            top = rel.split(os.sep)[0]
            if name.lower().endswith((".pak", ".zip")):
                paks += 1
                try:
                    with zipfile.ZipFile(path) as pak:
                        for entry in pak.infolist():
                            inner = entry.filename
                            ext = os.path.splitext(inner)[1].lower()
                            if ext in AUDIO_EXTS:
                                census[(top, ext)] += 1
                                if ext in (".bank", ".fsb", ".wem", ".bnk"):
                                    bank_paks[rel] += 1
                            if needle and needle in inner.lower():
                                matches.append(f"{rel} :: {inner}")
                except (zipfile.BadZipFile, OSError) as exc:
                    print(f"unreadable pak {rel}: {exc}")
            else:
                ext = os.path.splitext(name)[1].lower()
                if ext in AUDIO_EXTS:
                    census[(top, ext)] += 1
                    if needle and needle in rel.lower():
                        matches.append(rel)
    print(f"{paks} paks scanned under {root}\n")
    print("audio-ish entries by top folder / extension:")
    for (top, ext), count in sorted(census.items()):
        print(f"  {top:15} {ext:6} {count}")
    if bank_paks:
        print("\npaks containing bank/fsb/wem entries:")
        for rel, count in sorted(bank_paks.items()):
            print(f"  {rel}: {count}")
    if needle:
        print(f"\ninner paths containing {needle!r}: {len(matches)}")
        for match in matches[:50]:
            print(f"  {match}")
        if len(matches) > 50:
            print(f"  ... and {len(matches) - 50} more")
    return 0


if __name__ == "__main__":
    sys.exit(main())
