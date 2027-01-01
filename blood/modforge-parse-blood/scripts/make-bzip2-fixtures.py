#!/usr/bin/env python3
"""Generate bzip2 fixtures for bzip2.blood tests.

Uses Python's stdlib bz2 (libbz2) so the Blood decoder is
tested against the reference implementation, not itself.
Small fixtures embed their expected bytes; large ones embed
length + FNV-1a-64 of the expected output (the test hashes
the decoded bytes the same way).

Regenerate: python3 scripts/make-bzip2-fixtures.py
"""

import bz2
import random
from pathlib import Path


def fnv1a(data):
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def blood_bytes(data):
    lines = []
    for i in range(0, len(data), 16):
        chunk = data[i:i + 16]
        lines.append("        " + ", ".join(f"0x{b:02x}" for b in chunk) + ",")
    return "\n".join(lines) if lines else "        "


# name -> (plaintext, compresslevel)
rng = random.Random(0xB2192)
TEXT = (
    b"The quick brown fox jumps over the lazy dog. "
    b"Pack my box with five dozen liquor jugs! "
    b"Kingdom Come: Deliverance II mod archives ship as "
    b"zip, 7z and pak files; the parser must read them all.\n"
) * 400
# Varied repetitive: pattern with slowly changing bytes, so
# MTF/Huffman do real work but the fixture stays small.
REPETITIVE = bytes(((i // 977) + (i % 251)) & 0xFF for i in range(1024 * 1024))
RANDOM = bytes(rng.getrandbits(8) for _ in range(16 * 1024))
# Runs around the RLE1 boundaries (3/4/5, 259/260) + long run.
RUNS = b"".join(
    bytes([65 + (n % 26)]) * n
    for n in (1, 2, 3, 4, 5, 6, 100, 258, 259, 260, 261, 10000, 3, 4)
) + b"tail"
ALL_BYTES = bytes(range(256)) * 64
# > 900_000 bytes at level 1 (100k block) forces many blocks;
# at level 9 a 1.2 MB input forces two blocks. Use level 1
# with 350 kB: four blocks, still small compressed.
MULTI_BLOCK = bytes(((i * 31) >> 3) & 0xFF for i in range(350 * 1024))

FIXTURES = [
    ("empty", b"", 9),
    ("small", b"hello, bzip2 world!\n" * 3, 9),
    ("small_level1", b"hello, bzip2 world!\n" * 3, 1),
    ("one_byte", b"x", 9),
    ("runs", RUNS, 9),
    ("all_bytes", ALL_BYTES, 9),
    ("text", TEXT, 9),
    ("repetitive_1mb", REPETITIVE, 9),
    ("random_16kb", RANDOM, 9),
    ("multi_block", MULTI_BLOCK, 1),
]

out = ["""/// Generated bzip2 fixtures — do not edit by hand.
/// Regenerate with `python3 scripts/make-bzip2-fixtures.py`
/// (Python stdlib bz2 / libbz2 reference encoder).
/// Large fixtures carry expected length + FNV-1a-64 of the
/// plaintext instead of the plaintext itself.
namespace modforge_parse.archive.bzip2_fixtures
"""]

for name, plain, level in FIXTURES:
    comp = bz2.compress(plain, level)
    assert bz2.decompress(comp) == plain
    out.append(f"""
pub fn {name}() -> Vec<u8> {{
    [
{blood_bytes(comp)}
    ]
}}

pub const {name.upper()}_LEN: u64 = {len(plain)}
pub const {name.upper()}_FNV: u64 = {fnv1a(plain)}
""")
    if len(plain) <= 4096:
        out.append(f"""
pub fn expected_{name}() -> Vec<u8> {{
    [
{blood_bytes(plain)}
    ]
}}
""")
    print(f"{name}: plain {len(plain)} -> bz2 {len(comp)} (level {level})")

# Multi-stream: two complete streams concatenated (what
# bz2.BZ2Decompressor needs a second pass for; libbz2's
# BZ2_bzDecompress with avail_in left over). The Blood
# decoder accepts it as one decode call.
multi = bz2.compress(b"first stream. " * 50, 9) + bz2.compress(TEXT[:5000], 1)
plain_multi = b"first stream. " * 50 + TEXT[:5000]
assert bz2.decompress(multi) == plain_multi
out.append(f"""
pub fn multi_stream() -> Vec<u8> {{
    [
{blood_bytes(multi)}
    ]
}}

pub const MULTI_STREAM_LEN: u64 = {len(plain_multi)}
pub const MULTI_STREAM_FNV: u64 = {fnv1a(plain_multi)}
""")
print(f"multi_stream: plain {len(plain_multi)} -> bz2 {len(multi)}")

dest = Path(__file__).resolve().parent.parent / "bzip2_fixtures.blood"
dest.write_text("\n".join(out))
print(f"wrote {dest}")
