#!/usr/bin/env python3
"""Regenerate the committed cargo-fuzz corpus seeds under fuzz/corpus/.

Seeds are small valid inputs per target so libFuzzer starts from
structure instead of noise (the archive target especially: without a
valid RAR the unrar paths are never reached). Everything is built
here from scratch — no binary fixture of unknown origin. The RAR is
a minimal stored (method 0x30) RAR4 archive constructed byte by
byte; ModForge's own parser (unrar) verifies it in the test suite
(`archive_rar_seed_installs`).

Run: python3 scripts/make-fuzz-seeds.py
"""
import io
import pathlib
import struct
import tarfile
import zipfile
import zlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
CORPUS = ROOT / "fuzz" / "corpus"

MANIFEST = b"""<?xml version="1.0" encoding="UTF-8"?>
<kcd_mod><info><modid>seed_mod</modid><name>Seed Mod</name>
<description>seed</description><author>seed</author>
<version>1.0</version><created_on>2026-01-01</created_on>
<modifies_level>false</modifies_level></info></kcd_mod>
"""
LUA = b"-- seed\nSeedMod = {}\n"


def zip_bytes(entries):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in entries:
            z.writestr(name, data)
    return buf.getvalue()


def tar_bytes(entries, gz=False):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz" if gz else "w") as t:
        for name, data in entries:
            info = tarfile.TarInfo(name)
            info.size = len(data)
            t.addfile(info, io.BytesIO(data))
    raw = buf.getvalue()
    if not gz:
        # tarfile pads to a 10 KiB blocking factor; keep the
        # entries plus the two zero end blocks only.
        keep = len(raw.rstrip(b"\x00")) + 1024
        raw = raw[: (keep + 511) // 512 * 512]
    return raw


def rar4_stored(entries):
    """Minimal RAR4 archive, stored files only.

    Layout: signature, main header (0x73), one file header (0x74,
    flags 0x8000 = ADD_SIZE present) + data per entry, end header
    (0x7b). HEAD_CRC is the low 16 bits of the CRC32 of the header
    bytes after the CRC field; FILE_CRC is the data CRC32.
    """

    def header(kind, flags, body):
        size = 7 + len(body)
        head = struct.pack("<BHH", kind, flags, size) + body
        crc = zlib.crc32(head) & 0xFFFF
        return struct.pack("<H", crc) + head

    out = [b"Rar!\x1a\x07\x00"]
    out.append(header(0x73, 0x0000, b"\x00" * 6))
    for name, data in entries:
        name_b = name.encode()
        body = struct.pack(
            "<IIBIIBBHI",  # pack,unp,os,crc,ftime,ver,method,name_size,attr
            len(data),  # PACK_SIZE
            len(data),  # UNP_SIZE
            2,  # HOST_OS: Unix
            zlib.crc32(data) & 0xFFFFFFFF,  # FILE_CRC
            0,  # FTIME
            20,  # UNP_VER
            0x30,  # METHOD: store
            len(name_b),  # NAME_SIZE
            0o100644,  # ATTR
        ) + name_b
        out.append(header(0x74, 0x8000, body))
        out.append(data)
    out.append(header(0x7B, 0x0000, b""))
    return b"".join(out)


def write(target, name, data):
    path = CORPUS / target / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    print(f"{path.relative_to(ROOT)}: {len(data)} bytes")


def main():
    mod_entries = [
        ("seed_mod/mod.manifest", MANIFEST),
        ("seed_mod/Data/Scripts/Mods/seed_mod.lua", LUA),
    ]
    pak = zip_bytes(
        [
            ("Libs/Tables/rpg/perk__seed_mod.xml",
             b'<database><perks><perk perk_id="seed_perk"/></perks></database>'),
            ("Scripts/Mods/seed_mod.lua", LUA),
        ]
    )
    write("pak_reader", "seed-pak", pak)
    write("pak_reader", "seed-empty-zip", zip_bytes([]))

    # archive_install: first byte selects zip/7z/tar/tar.gz/rar.
    write("archive_install", "seed-zip", b"\x00" + zip_bytes(mod_entries))
    write("archive_install", "seed-tar", b"\x02" + tar_bytes(mod_entries))
    write("archive_install", "seed-tar-gz", b"\x03" + tar_bytes(mod_entries, gz=True))
    write("archive_install", "seed-rar", b"\x04" + rar4_stored(mod_entries))
    # No 7z writer in stdlib; the seeded harness covers 7z shapes and
    # libFuzzer mutations of the zip seed reach the 7z dispatcher.

    write(
        "xml_table",
        "seed-perk-table",
        b'<?xml version="1.0"?><database><perks>'
        b'<perk perk_id="seed_perk" ui_name="ui_seed"/></perks></database>',
    )
    write(
        "xml_table",
        "seed-loc-table",
        b"<Table><Row><Cell>ui_seed</Cell><Cell>Seed</Cell>"
        b"<Cell>Seed</Cell></Row></Table>",
    )

    write(
        "cfg_parse",
        "seed-cfg",
        b"; seed config\nsys_pakPriority = 1\n"
        b'bind "f5" "seed_action" -- comment\n'
        b"r_width=1920\nr_height = 1080 ; note\n",
    )

    # cargo-fuzz crash 2026-12-31: `--` comment text behind
    # `#` broke the render fixpoint.
    write("cfg_parse", "seed-cfg-dashes-comment", b"x=a #--#3#c\n")

    write(
        "xml_trivia",
        "seed-trivia",
        b'<?xml version="1.0" encoding="UTF-8"?>\n'
        b"<!-- seed --><database>\n  <perks>\n"
        b'    <perk perk_id="seed_perk" ui_name="ui_seed" />\n'
        b"  </perks>\n</database>\n",
    )
    # cargo-fuzz crash 2026-12-31: `--` comment text behind
    # `#` broke the render fixpoint.
    write("cfg_parse", "seed-cfg-dashes-comment", b"x=a #--#3#c\n")

    write(
        "xml_trivia",
        "seed-trivia-cdata",
        b"<Table><Row><Cell>ui_seed</Cell>"
        b"<Cell><![CDATA[Seed & <seed>]]></Cell></Row></Table>",
    )


if __name__ == "__main__":
    main()
