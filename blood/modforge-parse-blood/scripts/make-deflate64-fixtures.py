#!/usr/bin/env python3
"""Generate Deflate64 fixtures for deflate64.blood tests.

Python's stdlib has no Deflate64 encoder (zipfile only
knows ZIP_DEFLATED), so this script carries a small
reference encoder (bit writer + canonical Huffman +
token emission) and an independent reference decoder,
both written from RFC 1951 plus the three Deflate64
differences: 64 KiB window, length symbol 285 with 16
extra bits (lengths 3..65538), distance symbols 30/31
with 14 extra bits (distances to 65536).

Cross-checks, so the fixtures are not just the decoder
under test mirrored:
  * every valid fixture is decoded by the reference
    decoder here and compared to the expected bytes;
  * fixtures whose tokens stay inside plain DEFLATE
    (length <= 258 via symbols <= 284, distance <= 32768)
    are also decoded by zlib (raw inflate);
  * if an `unzip` binary is present, each valid fixture
    is wrapped in a zip entry with method 9 (Deflate64)
    and extracted with it; a successful extraction must
    match, an unsupported-method refusal is reported.

Regenerate: python3 scripts/make-deflate64-fixtures.py
"""

import heapq
import shutil
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

LENGTH_BASE = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17,
               19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99,
               115, 131, 163, 195, 227, 3]          # 285: base 3
LENGTH_EXTRA = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1,
                2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4,
                5, 5, 5, 5, 16]                    # 285: 16 bits
DIST_BASE = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49,
             65, 97, 129, 193, 257, 385, 513, 769, 1025,
             1537, 2049, 3073, 4097, 6145, 8193, 12289,
             16385, 24577, 32769, 49153]           # 30/31: 64K
DIST_EXTRA = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5,
              6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11,
              12, 12, 13, 13, 14, 14]
CL_ORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4,
            12, 3, 13, 2, 14, 1, 15]


def fnv1a(data):
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


# ---- reference encoder ----

class BitWriter:
    def __init__(self):
        self.out = bytearray()
        self.buf = 0
        self.cnt = 0

    def bits(self, value, count):
        """Extra-bit field / header field, LSB first."""
        self.buf |= (value & ((1 << count) - 1)) << self.cnt
        self.cnt += count
        while self.cnt >= 8:
            self.out.append(self.buf & 0xFF)
            self.buf >>= 8
            self.cnt -= 8

    def code(self, code, length):
        """Huffman code, most-significant bit first."""
        rev = 0
        for i in range(length):
            rev = (rev << 1) | ((code >> i) & 1)
        self.bits(rev, length)

    def align(self):
        if self.cnt:
            self.out.append(self.buf & 0xFF)
            self.buf = 0
            self.cnt = 0

    def bytes(self):
        self.align()
        return bytes(self.out)


def canonical_codes(lengths):
    """symbol -> (code, length) for a length table."""
    counts = [0] * 16
    for ln in lengths:
        counts[ln] += 1
    counts[0] = 0
    next_code = [0] * 16
    code = 0
    for ln in range(1, 16):
        code = (code + counts[ln - 1]) << 1
        next_code[ln] = code
    out = {}
    for sym, ln in enumerate(lengths):
        if ln:
            out[sym] = (next_code[ln], ln)
            next_code[ln] += 1
    return out


def length_symbol(length):
    if length > 258:
        return 285, 16, length - 3
    for i in range(28):
        base, extra = LENGTH_BASE[i], LENGTH_EXTRA[i]
        if base <= length <= base + (1 << extra) - 1:
            return 257 + i, extra, length - base
    raise AssertionError(length)


def dist_symbol(dist):
    for i in range(32):
        base, extra = DIST_BASE[i], DIST_EXTRA[i]
        if base <= dist <= base + (1 << extra) - 1:
            return i, extra, dist - base
    raise AssertionError(dist)


def emit_tokens(w, tokens, lit_codes, dist_codes, emit_end=True):
    for tok in tokens:
        if tok[0] == "lit":
            w.code(*lit_codes[tok[1]])
        elif tok[0] == "match":
            sym, extra, val = length_symbol(tok[1])
            w.code(*lit_codes[sym])
            if extra:
                w.bits(val, extra)
            dsym, dextra, dval = dist_symbol(tok[2])
            w.code(*dist_codes[dsym])
            if dextra:
                w.bits(dval, dextra)
        elif tok[0] == "raw":
            for bit in tok[1]:
                w.bits(bit, 1)
        elif tok[0] == "sym":
            w.code(*lit_codes[tok[1]])
        else:
            raise AssertionError(tok)
    if emit_end:
        w.code(*lit_codes[256])


def fixed_lengths():
    lit = [8] * 144 + [9] * 112 + [7] * 24 + [8] * 8
    return lit, [5] * 32


def fixed_block(tokens, final=True):
    w = BitWriter()
    w.bits(1 if final else 0, 1)
    w.bits(1, 2)
    lit, dist = fixed_lengths()
    emit_tokens(w, tokens, canonical_codes(lit),
                canonical_codes(dist))
    return w.bytes()


def stored_block(data, final=True):
    assert len(data) <= 65535
    w = BitWriter()
    w.bits(1 if final else 0, 1)
    w.bits(0, 2)
    w.align()
    w.out += struct.pack("<HH", len(data), len(data) ^ 0xFFFF)
    w.out += data
    return w.bytes()


def huffman_lengths(freqs):
    """Length-limited-free Huffman lengths for the small
    alphabets used here (depth stays well under 15)."""
    items = [(f, i, [s]) for i, (s, f) in enumerate(
        sorted(freqs.items())) if f > 0]
    if len(items) == 1:
        return {items[0][2][0]: 1}
    heapq.heapify(items)
    depth = {s: 0 for s in freqs if freqs[s] > 0}
    counter = len(items)
    while len(items) > 1:
        f1, _, g1 = heapq.heappop(items)
        f2, _, g2 = heapq.heappop(items)
        for s in g1 + g2:
            depth[s] += 1
        heapq.heappush(items, (f1 + f2, counter, g1 + g2))
        counter += 1
    assert max(depth.values()) <= 15
    return depth


def rle_lengths(seq):
    """Encode a code-length sequence with 16/17/18
    repeats where they pay. Returns [(symbol, extra
    bits, value)]."""
    out = []
    i = 0
    while i < len(seq):
        run = 1
        while i + run < len(seq) and seq[i + run] == seq[i]:
            run += 1
        value = seq[i]
        if value == 0 and run >= 11:
            take = min(run, 138)
            out.append((18, 7, take - 11))
            i += take
        elif value == 0 and run >= 3:
            take = min(run, 10)
            out.append((17, 3, take - 3))
            i += take
        elif run >= 4 and i > 0:
            # First copy literal, rest as 16-repeats.
            out.append((value, 0, 0))
            rest = run - 1
            i += 1
            while rest >= 3:
                take = min(rest, 6)
                out.append((16, 2, take - 3))
                rest -= take
                i += take
            while rest:
                out.append((value, 0, 0))
                rest -= 1
                i += 1
        else:
            out.append((value, 0, 0))
            i += 1
    return out


def dynamic_block(tokens, final=True, lit_lengths=None,
                  dist_lengths=None, length_seq=None,
                  cl_lengths=None, emit_end=True):
    """Dynamic block. With no explicit tables, lengths
    come from token frequencies (Huffman). Explicit
    tables/length sequences build the corrupt shapes."""
    if lit_lengths is None:
        lit_freq = {256: 1}
        dist_freq = {}
        for tok in tokens:
            if tok[0] == "lit":
                lit_freq[tok[1]] = lit_freq.get(tok[1], 0) + 1
            elif tok[0] == "match":
                sym, _, _ = length_symbol(tok[1])
                lit_freq[sym] = lit_freq.get(sym, 0) + 1
                dsym, _, _ = dist_symbol(tok[2])
                dist_freq[dsym] = dist_freq.get(dsym, 0) + 1
        lit_map = huffman_lengths(lit_freq)
        hlit = max(257, max(lit_map) + 1)
        lit_lengths = [lit_map.get(s, 0) for s in range(hlit)]
        if dist_freq:
            dist_map = huffman_lengths(dist_freq)
            hdist = max(dist_map) + 1
            dist_lengths = [dist_map.get(s, 0)
                            for s in range(hdist)]
        else:
            dist_lengths = [0]
    hlit = len(lit_lengths)
    hdist = len(dist_lengths)
    if length_seq is None:
        length_seq = rle_lengths(lit_lengths + dist_lengths)
    if cl_lengths is None:
        cl_freq = {}
        for sym, _, _ in length_seq:
            cl_freq[sym] = cl_freq.get(sym, 0) + 1
        cl_map = huffman_lengths(cl_freq)
        cl_lengths = [cl_map.get(s, 0) for s in range(19)]
    hclen = 4
    for i, sym in enumerate(CL_ORDER):
        if cl_lengths[sym]:
            hclen = max(hclen, i + 1)
    w = BitWriter()
    w.bits(1 if final else 0, 1)
    w.bits(2, 2)
    w.bits(hlit - 257, 5)
    w.bits(hdist - 1, 5)
    w.bits(hclen - 4, 4)
    for i in range(hclen):
        w.bits(cl_lengths[CL_ORDER[i]], 3)
    cl_codes = canonical_codes(cl_lengths)
    for sym, extra, val in length_seq:
        w.code(*cl_codes[sym])
        if extra:
            w.bits(val, extra)
    emit_tokens(w, tokens, canonical_codes(lit_lengths),
                canonical_codes(dist_lengths),
                emit_end=emit_end)
    return w.bytes()


def lz_tokens(data, max_len=65538, max_dist=65536):
    """Greedy LZ77 tokenization, small inputs only."""
    tokens = []
    i = 0
    while i < len(data):
        best_len, best_dist = 0, 0
        start = max(0, i - max_dist)
        for j in range(start, i):
            length = 0
            while (i + length < len(data)
                   and length < max_len
                   and data[j + (length % (i - j))]
                   == data[i + length]):
                length += 1
            if length > best_len:
                best_len, best_dist = length, i - j
        if best_len >= 3:
            tokens.append(("match", best_len, best_dist))
            i += best_len
        else:
            tokens.append(("lit", data[i]))
            i += 1
    return tokens


def apply_tokens(tokens, history=b""):
    out = bytearray(history)
    for tok in tokens:
        if tok[0] == "lit":
            out.append(tok[1])
        elif tok[0] == "match":
            for _ in range(tok[1]):
                out.append(out[-tok[2]])
    return bytes(out)


# ---- reference decoder (verification only) ----

class BitReader:
    def __init__(self, data):
        self.data = data
        self.at = 0
        self.buf = 0
        self.cnt = 0

    def bits(self, count):
        while self.cnt < count:
            if self.at >= len(self.data):
                raise ValueError("truncated")
            self.buf |= self.data[self.at] << self.cnt
            self.at += 1
            self.cnt += 8
        value = self.buf & ((1 << count) - 1) if count else 0
        self.buf >>= count
        self.cnt -= count
        return value

    def align(self):
        drop = self.cnt % 8
        self.buf >>= drop
        self.cnt -= drop


def decode_symbol(r, lengths):
    counts = [0] * 16
    for ln in lengths:
        counts[ln] += 1
    symbols = [s for ln in range(1, 16)
               for s, l in enumerate(lengths) if l == ln]
    code = first = index = 0
    for ln in range(1, 16):
        code = (code << 1) | r.bits(1)
        if code - first < counts[ln]:
            return symbols[index + code - first]
        index += counts[ln]
        first = (first + counts[ln]) << 1
    raise ValueError("undefined code")


def ref_decode(data):
    r = BitReader(data)
    out = bytearray()
    while True:
        final = r.bits(1)
        btype = r.bits(2)
        if btype == 0:
            r.align()
            length = r.bits(16)
            assert length == (r.bits(16) ^ 0xFFFF)
            for _ in range(length):
                out.append(r.bits(8))
        elif btype in (1, 2):
            if btype == 1:
                lit_lengths, dist_lengths = fixed_lengths()
            else:
                hlit = r.bits(5) + 257
                hdist = r.bits(5) + 1
                hclen = r.bits(4) + 4
                cl = [0] * 19
                for i in range(hclen):
                    cl[CL_ORDER[i]] = r.bits(3)
                lengths = []
                while len(lengths) < hlit + hdist:
                    sym = decode_symbol(r, cl)
                    if sym < 16:
                        lengths.append(sym)
                    elif sym == 16:
                        lengths += [lengths[-1]] * (3 + r.bits(2))
                    elif sym == 17:
                        lengths += [0] * (3 + r.bits(3))
                    else:
                        lengths += [0] * (11 + r.bits(7))
                lit_lengths = lengths[:hlit]
                dist_lengths = lengths[hlit:]
            while True:
                sym = decode_symbol(r, lit_lengths)
                if sym < 256:
                    out.append(sym)
                elif sym == 256:
                    break
                else:
                    length = (LENGTH_BASE[sym - 257]
                              + r.bits(LENGTH_EXTRA[sym - 257]))
                    dsym = decode_symbol(r, dist_lengths)
                    dist = (DIST_BASE[dsym]
                            + r.bits(DIST_EXTRA[dsym]))
                    assert dist <= len(out), "distance too far"
                    for _ in range(length):
                        out.append(out[-dist])
        else:
            raise ValueError("reserved btype")
        if final:
            return bytes(out)


# ---- fixtures ----

HELLO = b"hello, deflate64 world!\n" * 3
TEXT = (b"The quick brown fox jumps over the lazy dog. "
        b"Pack my box with five dozen liquor jugs! "
        b"Deflate64 stretches the window to 64 KiB and "
        b"the match length to 65538 bytes.\n") * 12

fixtures = {}   # name -> packed bytes
expected = {}   # name -> plaintext (valid fixtures)
plain_subset = set()  # also valid plain DEFLATE

# Empty final fixed block (just end-of-block).
fixtures["empty_fixed"] = fixed_block([])
expected["empty_fixed"] = b""
plain_subset.add("empty_fixed")

# Literals + a short match, fixed tables.
tokens = [("lit", b) for b in HELLO[:24]] + [("match", 48, 24)]
fixtures["hello_fixed"] = fixed_block(tokens)
expected["hello_fixed"] = apply_tokens(tokens)
assert expected["hello_fixed"] == HELLO
plain_subset.add("hello_fixed")

# Stored block, then a fixed block whose match reaches
# back into the stored bytes (window across blocks).
seed = bytes(range(256)) * 2
fixtures["stored_then_match"] = (
    stored_block(seed, final=False)
    + fixed_block([("match", 258, 512),
                   ("match", 42, 512),
                   ("lit", 0x21)]))
expected["stored_then_match"] = seed + (seed * 2)[:300] + b"!"
plain_subset.add("stored_then_match")

# One literal, then symbol 285 with 16 extra bits:
# length 65538 (the Deflate64 maximum), then a tail.
tokens = [("lit", 0x41), ("match", 65538, 1),
          ("match", 4461, 1)]
fixtures["long_match"] = fixed_block(tokens)
expected["long_match"] = apply_tokens(tokens)
assert len(expected["long_match"]) == 70000

# Distance 65536 (symbol 31): 32 KiB of pattern A, then
# 32 KiB of pattern B, then a match that must reach all
# the way back to A. A decoder that caps the window at
# 32 KiB or misreads symbol 31 produces B bytes instead.
seed_a = bytes((i * 7 + 3) & 0xFF for i in range(128))
seed_b = bytes((i * 13 + 200) & 0xFF for i in range(128))
tokens = ([("lit", b) for b in seed_a]
          + [("match", 32768 - 128, 128)]
          + [("lit", b) for b in seed_b]
          + [("match", 32768 - 128, 128)]
          + [("match", 64, 65536)])
fixtures["far_match"] = fixed_block(tokens)
expected["far_match"] = apply_tokens(tokens)
assert len(expected["far_match"]) == 65536 + 64
assert expected["far_match"][-64:] == seed_a[:64]

# Distance 40000 (symbol 30) over a two-pattern history.
tokens = ([("lit", b) for b in seed_a]
          + [("match", 20000 - 128, 128)]
          + [("lit", b) for b in seed_b]
          + [("match", 20000 - 128, 128)]
          + [("match", 50, 40000)])
fixtures["dist30_match"] = fixed_block(tokens)
expected["dist30_match"] = apply_tokens(tokens)
assert len(expected["dist30_match"]) == 40050

# Dynamic Huffman block over text, greedy tokens capped
# to plain-DEFLATE lengths/distances so zlib can check
# the same stream.
tokens = lz_tokens(TEXT, max_len=258, max_dist=32768)
fixtures["dynamic_text"] = dynamic_block(tokens)
expected["dynamic_text"] = TEXT
plain_subset.add("dynamic_text")

# Dynamic block whose match uses symbol 285 (length
# 5000) and distance symbol 30: dynamic tables must
# carry those symbols too.
tokens = ([("lit", b) for b in seed_a]
          + [("match", 40000 - 128, 128)]
          + [("match", 5000, 40000)])
fixtures["dynamic_long_far"] = dynamic_block(tokens)
expected["dynamic_long_far"] = apply_tokens(tokens)

# Plain-DEFLATE subset in a fixed block (zlib oracle).
plain = b"abcabcabcabc" + b"xyz" * 40 + b"abcabc"
tokens = lz_tokens(plain, max_len=258, max_dist=32768)
fixtures["plain_subset"] = fixed_block(tokens)
expected["plain_subset"] = plain
plain_subset.add("plain_subset")

# ---- corrupt shapes (refusals, never wrong bytes) ----

fixtures["corrupt_reserved_btype"] = bytes([0b111])

w = BitWriter()
w.bits(1, 1)
w.bits(0, 2)
w.align()
w.out += struct.pack("<HH", 5, 0x1234) + b"hello"
fixtures["corrupt_stored_nlen"] = w.bytes()

# Match distance 2 with only 1 byte decoded.
fixtures["corrupt_dist_too_far"] = fixed_block(
    [("lit", 0x41), ("match", 3, 2)])

# Literal/length symbol 286 (fixed table has the code,
# the format forbids the symbol).
fixtures["corrupt_symbol_286"] = fixed_block([("sym", 286)])

# Dynamic header, HLIT field 30 (287 codes).
w = BitWriter()
w.bits(1, 1)
w.bits(2, 2)
w.bits(30, 5)
w.bits(0, 5)
w.bits(0, 4)
fixtures["corrupt_hlit"] = w.bytes()

# Over-subscribed literal table: three 1-bit codes.
lit_lengths = [0] * 257
lit_lengths[65] = lit_lengths[66] = lit_lengths[256] = 1
fixtures["corrupt_oversubscribed"] = dynamic_block(
    [], lit_lengths=lit_lengths, dist_lengths=[1])

# Code-length repeat (16) as the very first length.
cl_lengths = [0] * 19
cl_lengths[16] = 1
cl_lengths[0] = 1
fixtures["corrupt_cl_repeat_first"] = dynamic_block(
    [], lit_lengths=[0] * 257, dist_lengths=[0],
    length_seq=[(16, 2, 0)], cl_lengths=cl_lengths,
    emit_end=False)

# Undefined Huffman code: incomplete literal table
# (65 -> "0", 256 -> "10"), then the undefined "11".
lit_lengths = [0] * 257
lit_lengths[65] = 1
lit_lengths[256] = 2
fixtures["corrupt_undefined_code"] = dynamic_block(
    [("raw", [1, 1])], lit_lengths=lit_lengths,
    dist_lengths=[1])

# ---- verification ----

for name, plain in expected.items():
    got = ref_decode(fixtures[name])
    assert got == plain, f"{name}: reference decoder mismatch"
    if name in plain_subset:
        got = zlib.decompress(fixtures[name], -15)
        assert got == plain, f"{name}: zlib mismatch"

unzip = shutil.which("unzip")
if unzip:
    for name, plain in expected.items():
        packed = fixtures[name]
        crc = zlib.crc32(plain) & 0xFFFFFFFF
        local = struct.pack(
            "<IHHHHHIIIHH", 0x04034B50, 21, 0, 9, 0, 0,
            crc, len(packed), len(plain), 1, 0) + b"f" + packed
        central = struct.pack(
            "<IHHHHHHIIIHHHHHII", 0x02014B50, 21, 21, 0, 9,
            0, 0, crc, len(packed), len(plain), 1, 0, 0, 0,
            0, 0, 0) + b"f"
        end = struct.pack("<IHHHHIIH", 0x06054B50, 0, 0, 1,
                          1, len(central), len(local), 0)
        with tempfile.NamedTemporaryFile(
                suffix=".zip", delete=False) as fh:
            fh.write(local + central + end)
            path = fh.name
        proc = subprocess.run([unzip, "-p", path],
                              capture_output=True)
        Path(path).unlink()
        if proc.returncode == 0:
            assert proc.stdout == plain, \
                f"{name}: unzip mismatch"
            print(f"{name}: unzip method-9 extraction ok")
        else:
            print(f"{name}: unzip cannot extract method 9 "
                  f"({proc.stderr.decode(errors='replace').strip()[:80]})")

# ---- emit Blood fixtures ----

def blood_bytes(data):
    lines = []
    for i in range(0, len(data), 16):
        chunk = data[i:i + 16]
        lines.append("        " + ", ".join(
            f"0x{b:02x}" for b in chunk) + ",")
    return "\n".join(lines) if lines else "        "


out = ["""// ---- generated fixtures: do not edit by hand ----
// Regenerate with `python3 scripts/make-deflate64-fixtures.py`
// (reference encoder/decoder in the script; plain-DEFLATE
// subset fixtures cross-checked against zlib, method-9
// zip wrapping cross-checked against `unzip` when it
// supports Deflate64).
"""]
for name, data in fixtures.items():
    out.append(f"""
priv fn {name}() -> Vec<u8> {{
    [
{blood_bytes(data)}
    ]
}}
""")
for name, plain in expected.items():
    if len(plain) <= 4096:
        out.append(f"""
priv fn expected_{name}() -> Vec<u8> {{
    [
{blood_bytes(plain)}
    ]
}}
""")
    out.append(f"""
priv const {name.upper()}_LEN: u64 = {len(plain)}
priv const {name.upper()}_FNV: u64 = 0x{fnv1a(plain):016x}
""")

dest = (Path(__file__).resolve().parent.parent
        / "deflate64_tests.blood")
text = dest.read_text()
begin = "// BEGIN GENERATED FIXTURES"
end = "// END GENERATED FIXTURES"
section = begin + "\n" + "\n".join(out) + "\n" + end + "\n"
if begin in text:
    head, rest = text.split(begin, 1)
    _, tail = rest.split(end, 1)
    dest.write_text(head + section + tail.lstrip("\n"))
else:
    dest.write_text(text.rstrip("\n") + "\n\n" + section)
for name, data in fixtures.items():
    print(f"{name}: {len(data)} packed bytes")
print(f"wrote {dest}")
