#!/usr/bin/env python3
"""Generate RAR4/RAR5 fixtures for rar.blood tests.

No unrar / rar binary exists in the sandbox, so these
archives are hand-crafted from the RAR format technotes
(RAR4 block headers; RAR5 vint headers) with header and
file CRC32s computed by binascii (the standard CRC-32
both formats use). That makes the fixtures spec-shaped
and internally CRC-consistent, but they are NOT output
of a reference archiver: a spec misreading shared by
this writer and the Blood reader would not be caught
here. Stored entries carry their plaintext verbatim;
"compressed" fixtures carry dummy packed bytes under a
compression method, which is exactly what listing and
the typed extraction refusal need.

Regenerate: python3 scripts/make-rar-fixtures.py
"""

import binascii
import struct
from pathlib import Path

HELLO = b"hello, rar world!\n"
MANIFEST = (
    b"<kcd_mod><info><modid>cool_mod</modid>"
    b"<name>Cool</name></info></kcd_mod>"
)
UBER = "über den Wolken\n".encode("utf-8")
DOS_TIME = 0x5A21_4C00  # arbitrary packed DOS date/time


def crc32(data):
    return binascii.crc32(data) & 0xFFFFFFFF


def blood_bytes(data):
    lines = []
    for i in range(0, len(data), 16):
        chunk = data[i:i + 16]
        lines.append("        " + ", ".join(f"0x{b:02x}" for b in chunk) + ",")
    return "\n".join(lines) if lines else "        "


# ── RAR4 ──────────────────────────────────────────────
# Block: HEAD_CRC u16 (low half of CRC32 of the rest of
# the header), HEAD_TYPE u8, HEAD_FLAGS u16, HEAD_SIZE
# u16, then ADD_SIZE u32 (= packed size) when flag
# 0x8000 is set, then the type-specific fields; the data
# area of ADD_SIZE bytes follows the header.

RAR4_SIG = bytes([0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x00])


def rar4_block(block_type, flags, body, data=b""):
    head_size = 7 + len(body)
    header = struct.pack("<BHH", block_type, flags, head_size) + body
    return struct.pack("<H", crc32(header) & 0xFFFF) + header + data


def rar4_main(flags=0):
    return rar4_block(0x73, flags, struct.pack("<HI", 0, 0))


def rar4_end():
    return rar4_block(0x7B, 0, b"")


def rar4_file(name, data, method=0x30, flags=0, host=2, attr=0x20,
              crc=None, packed=None, name_field=None, salt=b""):
    """One FILE_HEAD block. `packed` defaults to `data`
    (the stored shape); compressed fixtures pass dummy
    packed bytes. Directory entries pass dict bits in
    flags (0x00E0) and empty data."""
    if packed is None:
        packed = data
    if crc is None:
        crc = crc32(data)
    if name_field is None:
        name_field = name
    body = struct.pack(
        "<IIBIIBBHI",
        len(packed), len(data), host, crc, DOS_TIME,
        29, method, len(name_field), attr,
    ) + name_field + salt
    return rar4_block(0x74, 0x8000 | flags, body, packed)


def rar4_unicode_name():
    """`über.txt` in RAR4's encoded-unicode name form:
    ASCII stand-in, NUL, high byte, then flag groups of
    four 2-bit selectors (0 = ASCII byte, 1 = byte with
    the high byte, 2 = explicit u16, 3 = copy run)."""
    plain = b"uber.txt"
    # ü = U+00FC: high byte 0, low byte 0xFC, selector 1;
    # the other three of the first group are selector 0.
    enc = bytes([0x00, 0b01_00_00_00, 0xFC]) + b"ber"
    enc += bytes([0b00_00_00_00]) + b".txt"
    return plain + b"\x00" + enc


def build_rar4_stored():
    # Solid main header: stored entries extract anyway.
    return b"".join([
        RAR4_SIG,
        rar4_main(flags=0x0008),  # MHD_SOLID
        rar4_file(b"cool_mod", b"", flags=0x00E0, attr=0x10),
        rar4_file(b"cool_mod\\hello.txt", HELLO),
        rar4_file(b"cool_mod\\mod.manifest", MANIFEST),
        rar4_file(b"cool_mod\\empty.txt", b""),
        rar4_end(),
    ])


def build_rar4_unicode():
    return b"".join([
        RAR4_SIG,
        rar4_main(),
        rar4_file(b"", UBER, flags=0x0200,
                  name_field=rar4_unicode_name()),
        # Unix-host symlink: attr is a unix mode, the
        # stored data is the link target.
        rar4_file(b"link.txt", "über.txt".encode("utf-8"),
                  host=3, attr=0o120777),
        rar4_end(),
    ])


def build_rar4_compressed():
    return b"".join([
        RAR4_SIG,
        rar4_main(flags=0x0008),
        rar4_file(b"cool_mod\\hello.txt", HELLO * 40,
                  method=0x33, packed=b"\xde\xad\xbe\xef" * 8),
        rar4_end(),
    ])


def build_rar4_encrypted_file():
    # LHD_PASSWORD (0x0004) + LHD_SALT (0x0400): 8 salt
    # bytes after the name; packed bytes are not the
    # plaintext.
    return b"".join([
        RAR4_SIG,
        rar4_main(),
        rar4_file(b"secret.txt", HELLO, flags=0x0004 | 0x0400,
                  packed=bytes(len(HELLO)), salt=b"12345678"),
        rar4_end(),
    ])


def build_rar4_encrypted_headers():
    # MHD_BLOCK_HEADERS_ENCRYPTED (0x0080): everything
    # after the main header is ciphertext in a real
    # archive; listing must refuse by name.
    return RAR4_SIG + rar4_main(flags=0x0080) + bytes(64)


def build_rar4_bad_crc():
    return b"".join([
        RAR4_SIG,
        rar4_main(),
        rar4_file(b"hello.txt", HELLO, crc=crc32(HELLO) ^ 1),
        rar4_end(),
    ])


# ── RAR5 ──────────────────────────────────────────────
# Header: CRC32 u32 over everything after it up to the
# data area, header size vint (bytes from header type
# to end of extra area), header type vint, header flags
# vint, [extra size vint], [data size vint], fields,
# extra area, data area. Vints are 7-bit little-endian
# groups with the high bit as continuation.

RAR5_SIG = bytes([0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x01, 0x00])


def vint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def rar5_header(header_type, fields, extra=b"", data=None, flags=0):
    if extra:
        flags |= 0x0001
    if data is not None:
        flags |= 0x0002
    body = vint(header_type) + vint(flags)
    if extra:
        body += vint(len(extra))
    if data is not None:
        body += vint(len(data))
    body += fields + extra
    sized = vint(len(body)) + body
    return struct.pack("<I", crc32(sized)) + sized + (data or b"")


def rar5_main(flags=0):
    return rar5_header(1, vint(flags))


def rar5_end(more_volumes=False):
    return rar5_header(5, vint(1 if more_volumes else 0))


def rar5_extra_record(record_type, data):
    return vint(len(vint(record_type)) + len(data)) + vint(record_type) + data


def rar5_file(name, data, method=0, file_flags=0x0004, attr=0x20,
              host=0, packed=None, extra=b"", crc=None, solid=False,
              header_flags=0, unknown_size=False):
    """One file header. file_flags bit 0x0004 = data
    CRC32 present (the default here); bit 0x0001 =
    directory. Compression info: version 0, solid bit
    6, method in bits 7..9."""
    if packed is None:
        packed = data
    if crc is None:
        crc = crc32(data)
    if unknown_size:
        file_flags |= 0x0008
    fields = vint(file_flags)
    if not unknown_size:
        fields += vint(len(data))
    fields += vint(attr)
    if file_flags & 0x0002:
        fields += struct.pack("<I", 1_700_000_000)
    if file_flags & 0x0004:
        fields += struct.pack("<I", crc)
    comp = (method << 7) | (0x40 if solid else 0)
    name_bytes = name.encode("utf-8")
    fields += vint(comp) + vint(host) + vint(len(name_bytes)) + name_bytes
    return rar5_header(2, fields, extra=extra, data=packed,
                       flags=header_flags)


def build_rar5_stored():
    # Redirection extra record: type 5, payload =
    # redirection type 1 (unix symlink), flags 0,
    # target name.
    target = "über.txt".encode("utf-8")
    redirect = rar5_extra_record(
        5, vint(1) + vint(0) + vint(len(target)) + target)
    return b"".join([
        RAR5_SIG,
        rar5_main(flags=0x0004),  # solid archive
        rar5_file("cool_mod", b"", file_flags=0x0001 | 0x0004, attr=0x10),
        rar5_file("cool_mod/hello.txt", HELLO, solid=True),
        rar5_file("cool_mod/über.txt", UBER, solid=True),
        rar5_file("cool_mod/mod.manifest", MANIFEST, solid=True),
        rar5_file("link.txt", b"", extra=redirect, host=1,
                  attr=0o120777),
        rar5_file("cool_mod/empty.txt", b""),
        rar5_end(),
    ])


def build_rar5_compressed():
    return b"".join([
        RAR5_SIG,
        rar5_main(),
        rar5_file("cool_mod/hello.txt", HELLO * 40, method=3,
                  packed=b"\xde\xad\xbe\xef" * 8),
        rar5_end(),
    ])


def build_rar5_encrypted_header():
    # Header type 4 (archive encryption): version,
    # flags, KDF count byte, 16-byte salt. Everything
    # after it is ciphertext in a real archive.
    fields = vint(0) + vint(0) + bytes([19]) + bytes(16)
    return RAR5_SIG + rar5_header(4, fields) + bytes(64)


def build_rar5_encrypted_file():
    # Encryption extra record: type 1, version 0,
    # flags 0, KDF count, salt 16, IV 16.
    enc = rar5_extra_record(1, vint(0) + vint(0) + bytes([19]) + bytes(32))
    return b"".join([
        RAR5_SIG,
        rar5_main(),
        rar5_file("secret.txt", HELLO, extra=enc,
                  packed=bytes(len(HELLO))),
        rar5_end(),
    ])


def build_rar5_unknown_size():
    return b"".join([
        RAR5_SIG,
        rar5_main(),
        rar5_file("hello.txt", HELLO, unknown_size=True),
        rar5_end(),
    ])


def build_rar5_bad_crc():
    return b"".join([
        RAR5_SIG,
        rar5_main(),
        rar5_file("hello.txt", HELLO, crc=crc32(HELLO) ^ 1),
        rar5_end(),
    ])


FIXTURES = [
    ("rar4_stored", build_rar4_stored()),
    ("rar4_unicode", build_rar4_unicode()),
    ("rar4_compressed", build_rar4_compressed()),
    ("rar4_encrypted_file", build_rar4_encrypted_file()),
    ("rar4_encrypted_headers", build_rar4_encrypted_headers()),
    ("rar4_bad_crc", build_rar4_bad_crc()),
    ("rar5_stored", build_rar5_stored()),
    ("rar5_compressed", build_rar5_compressed()),
    ("rar5_encrypted_header", build_rar5_encrypted_header()),
    ("rar5_encrypted_file", build_rar5_encrypted_file()),
    ("rar5_bad_crc", build_rar5_bad_crc()),
    ("rar5_unknown_size", build_rar5_unknown_size()),
]

out = ["""/// Generated RAR fixtures — do not edit by hand.
/// Regenerate with `python3 scripts/make-rar-fixtures.py`
/// (hand-crafted from the RAR4/RAR5 technotes; no
/// reference archiver exists in the sandbox, so these
/// are spec-shaped and CRC-consistent, not archiver
/// output).
namespace modforge_parse.archive.rar_fixtures
"""]

for name, data in FIXTURES:
    out.append(f"""
pub fn {name}() -> Vec<u8> {{
    [
{blood_bytes(data)}
    ]
}}
""")
    print(f"{name}: {len(data)} bytes")

for name, plain in [("hello", HELLO), ("manifest", MANIFEST),
                    ("uber", UBER)]:
    out.append(f"""
pub fn expected_{name}() -> Vec<u8> {{
    [
{blood_bytes(plain)}
    ]
}}
""")

dest = Path(__file__).resolve().parent.parent / "rar_fixtures.blood"
dest.write_text("\n".join(out))
print(f"wrote {dest}")
