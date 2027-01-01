#!/usr/bin/env python3
"""Hand-craft .7z fixtures for sevenz.blood tests.

No py7zr / 7z binary in the sandbox, so this writes the 7z
container format directly (signature header, streams info,
files info, plain or encoded header) and uses Python's stdlib
lzma for real LZMA1/LZMA2/Delta/BCJ payloads. The BCJ x86
payload is produced by the reference converter below (written
from the Bra86 conversion rules) and cross-checked against
liblzma's FILTER_X86 in this script, so the fixture does not
just mirror the decoder under test. Output is a Blood source
file with one byte-vector function per fixture.

Regenerate: python3 scripts/make-sevenz-fixtures.py
"""

import bz2
import hashlib
import lzma
import struct
import zlib
from pathlib import Path

SIG = bytes([0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C])

# Property IDs
kEnd, kHeader, kArchiveProperties, kAdditionalStreamsInfo = 0x00, 0x01, 0x02, 0x03
kMainStreamsInfo, kFilesInfo, kPackInfo, kUnpackInfo = 0x04, 0x05, 0x06, 0x07
kSubStreamsInfo, kSize, kCRC, kFolder = 0x08, 0x09, 0x0A, 0x0B
kCodersUnpackSize, kNumUnpackStream, kEmptyStream = 0x0C, 0x0D, 0x0E
kEmptyFile, kAnti, kName, kCTime = 0x0F, 0x10, 0x11, 0x12
kATime, kMTime, kWinAttrib, kEncodedHeader = 0x13, 0x14, 0x15, 0x17
kStartPos, kDummy = 0x18, 0x19

CODER_COPY = b"\x00"
CODER_LZMA1 = b"\x03\x01\x01"
CODER_LZMA2 = b"\x21"
CODER_DELTA = b"\x03"
CODER_BCJ_X86 = b"\x03\x03\x01\x03"
CODER_BCJ2 = b"\x03\x03\x01\x1b"
CODER_BCJ_PPC = b"\x03\x03\x02\x05"
CODER_BCJ_IA64 = b"\x03\x03\x04\x01"
CODER_BCJ_ARM = b"\x03\x03\x05\x01"
CODER_BCJ_ARMTHUMB = b"\x03\x03\x07\x01"
CODER_BCJ_SPARC = b"\x03\x03\x08\x05"
CODER_PPMD = b"\x03\x04\x01"
CODER_AES = b"\x06\xf1\x07\x01"
CODER_BZIP2 = b"\x04\x02\x02"
CODER_DEFLATE64 = b"\x04\x01\x09"


def u64(n):
    """7z variable-length UINT64."""
    if n < 0x80:
        return bytes([n])
    # Spec encoding: leading ones count = extra bytes; remaining
    # bits of first byte are the high bits of the value.
    for extra in range(0, 9):
        if n < (1 << (7 * (extra + 1))) or extra == 8:
            if extra == 8:
                return b"\xff" + struct.pack("<Q", n)
            first = ((0xFF << (8 - extra)) & 0xFF) | (n >> (8 * extra))
            low = n & ((1 << (8 * extra)) - 1)
            return bytes([first]) + low.to_bytes(extra, "little") if extra else bytes([n])
    raise AssertionError


def bool_vec(flags):
    """Bit-packed booleans, MSB first."""
    out = bytearray((len(flags) + 7) // 8)
    for i, f in enumerate(flags):
        if f:
            out[i // 8] |= 0x80 >> (i % 8)
    return bytes(out)


def crc32(data):
    return zlib.crc32(data) & 0xFFFFFFFF


def lzma1_props(dict_size=1 << 20, lc=3, lp=0, pb=2):
    return bytes([(pb * 5 + lp) * 9 + lc]) + struct.pack("<I", dict_size)


def raw_lzma1(data, dict_size=1 << 20, lc=3, lp=0, pb=2):
    f = [{"id": lzma.FILTER_LZMA1, "dict_size": dict_size, "lc": lc, "lp": lp, "pb": pb}]
    return lzma.compress(data, format=lzma.FORMAT_RAW, filters=f)


def raw_lzma1_marker(data, dict_size=1 << 20):
    # FORMAT_ALONE with unknown size emits an end marker; strip
    # the 13-byte alone header to get a raw stream with marker.
    f = [{"id": lzma.FILTER_LZMA1, "dict_size": dict_size, "lc": 3, "lp": 0, "pb": 2}]
    alone = lzma.compress(data, format=lzma.FORMAT_ALONE, filters=f)
    return alone[13:]


def raw_lzma2(data, dict_size=1 << 20):
    f = [{"id": lzma.FILTER_LZMA2, "dict_size": dict_size}]
    return lzma.compress(data, format=lzma.FORMAT_RAW, filters=f)


def lzma2_prop(dict_size):
    # 7z LZMA2 property byte: (size/2^k - 2) encoding; use the
    # canonical table form: prop 40 = 0xFFFFFFFF, else
    # dict = (2 + (prop & 1)) << (prop // 2 + 11)
    for prop in range(40):
        if (2 + (prop & 1)) << (prop // 2 + 11) >= dict_size:
            return bytes([prop])
    return bytes([40])


def raw_delta_lzma1(data, dist=4, dict_size=1 << 20):
    f = [
        {"id": lzma.FILTER_DELTA, "dist": dist},
        {"id": lzma.FILTER_LZMA1, "dict_size": dict_size, "lc": 3, "lp": 0, "pb": 2},
    ]
    return lzma.compress(data, format=lzma.FORMAT_RAW, filters=f)


def _test_ms_byte(b):
    """Bra86: only operands whose top byte is 0x00/0xFF look
    like a plausible relative branch displacement."""
    return b == 0x00 or b == 0xFF


def bcj_x86_convert(data, start=0, encoding=True):
    """Reference BCJ x86 conversion (7-Zip Bra86 rules).

    E8/E9 (CALL/JMP rel32) operands are rewritten between
    relative and absolute form: encoding adds the virtual
    address of the next instruction (`start + pos + 5`),
    decoding subtracts it, all modulo 2^32. A history mask
    tracks recent E8/E9 bytes that were *not* converted
    (false positives inside other instructions/operands):
    when a candidate follows one closely, conversion only
    happens if the result's byte at the masked position
    would not itself look like a sign-extended top byte,
    with an XOR fixup retry. The converted top byte is
    stored as 0x00/0xFF from the result's sign bit.
    Candidates in the last 4 bytes (incomplete operand)
    are left alone.
    """
    out = bytearray(data)
    n = len(out)
    if n < 5:
        return bytes(out)
    prev_mask = 0
    last_pos = None
    pos = 0
    limit = n - 5
    while pos <= limit:
        if out[pos] not in (0xE8, 0xE9):
            pos += 1
            continue
        # Distance from the previous candidate; the initial
        # gap counts as > 5, so the mask starts clear.
        offset = pos - last_pos if last_pos is not None else 6 + pos
        last_pos = pos
        if offset > 5:
            prev_mask = 0
        else:
            for _ in range(offset):
                prev_mask = (prev_mask & 0x77) << 1
        b4 = out[pos + 4]
        if _test_ms_byte(b4) and (prev_mask >> 1) <= 4 and (prev_mask >> 1) != 3:
            src = struct.unpack_from("<I", out, pos + 1)[0]
            addr = (start + pos) & 0xFFFFFFFF
            while True:
                if encoding:
                    dest = (src + addr + 5) & 0xFFFFFFFF
                else:
                    dest = (src - (addr + 5)) & 0xFFFFFFFF
                if prev_mask == 0:
                    break
                i = [0, 1, 2, 2, 3][prev_mask >> 1]
                if not _test_ms_byte((dest >> (24 - i * 8)) & 0xFF):
                    break
                src = dest ^ ((1 << (32 - i * 8)) - 1)
            out[pos + 4] = (~(((dest >> 24) & 1) - 1)) & 0xFF
            out[pos + 3] = (dest >> 16) & 0xFF
            out[pos + 2] = (dest >> 8) & 0xFF
            out[pos + 1] = dest & 0xFF
            pos += 5
            prev_mask = 0
        else:
            pos += 1
            prev_mask |= 1
            if _test_ms_byte(b4):
                prev_mask |= 0x10
    return bytes(out)


def liblzma_filtered(data, filter_id, start=0):
    """Filtered bytes liblzma produces for a BCJ filter:
    compress with [BCJ, LZMA1], then strip the LZMA1 layer
    by decompressing with LZMA1 alone."""
    chain = [
        {"id": filter_id, "start_offset": start},
        {"id": lzma.FILTER_LZMA1, "dict_size": 1 << 20, "lc": 3, "lp": 0, "pb": 2},
    ]
    packed = lzma.compress(data, format=lzma.FORMAT_RAW, filters=chain)
    dec = lzma.LZMADecompressor(format=lzma.FORMAT_RAW, filters=[chain[1]])
    out = dec.decompress(packed, len(data))
    assert len(out) == len(data)
    return out


def raw_bcj_lzma1(data, filter_id, start=0):
    """Packed bytes for a [BCJ, LZMA1] coder chain."""
    chain = [
        {"id": filter_id, "start_offset": start},
        {"id": lzma.FILTER_LZMA1, "dict_size": 1 << 20, "lc": 3, "lp": 0, "pb": 2},
    ]
    return lzma.compress(data, format=lzma.FORMAT_RAW, filters=chain)


class Folder:
    """One folder: coder chain (decode order last-first is the
    7z listing order: coders are listed in encoding order, i.e.
    first coder applied first when encoding)."""

    def __init__(self, coders, packed, unpack_size, digest=None):
        # coders: list of (id_bytes, props_bytes_or_None, unpack_size_of_coder_output)
        self.coders = coders
        self.packed = packed
        self.unpack_size = unpack_size
        self.digest = digest


def streams_info(folders, pack_pos=0, substream_counts=None,
                 substream_sizes=None, substream_crcs=None):
    """StreamsInfo for the given folders (packed data already
    concatenated by caller in folder order)."""
    out = bytearray()
    # PackInfo
    out.append(kPackInfo)
    out += u64(pack_pos)
    out += u64(len(folders))
    out.append(kSize)
    for fo in folders:
        out += u64(len(fo.packed))
    out.append(kEnd)
    # UnpackInfo
    out.append(kUnpackInfo)
    out.append(kFolder)
    out += u64(len(folders))
    out.append(0)  # external = 0
    for fo in folders:
        out += u64(len(fo.coders))
        for cid, props, _usize in fo.coders:
            flags = len(cid) | (0x20 if props is not None else 0)
            out.append(flags)
            out += cid
            if props is not None:
                out += u64(len(props))
                out += props
        # bind pairs: total in = total out = num coders (1 each);
        # bind coder i output to coder i+1 input... 7z binds:
        # for chain c0 -> c1 -> ... the packed stream enters the
        # LAST coder; bind pairs (in_index, out_index) connect
        # coder i's input to coder i-1's output. Stream indices
        # are global per folder in coder order.
        for i in range(1, len(fo.coders)):
            out += u64(i)      # in stream index (coder i input)
            out += u64(i - 1)  # out stream index (coder i-1 output)
    out.append(kCodersUnpackSize)
    for fo in folders:
        for _cid, _props, usize in fo.coders:
            out += u64(usize)
    # folder digests
    digests = [fo.digest for fo in folders]
    out.append(kCRC)
    if all(d is not None for d in digests):
        out.append(1)
        for d in digests:
            out += struct.pack("<I", d)
    else:
        out.append(0)
        out += bool_vec([d is not None for d in digests])
        for d in digests:
            if d is not None:
                out += struct.pack("<I", d)
    out.append(kEnd)  # end UnpackInfo
    if substream_counts is not None:
        out.append(kSubStreamsInfo)
        out.append(kNumUnpackStream)
        for c in substream_counts:
            out += u64(c)
        if substream_sizes is not None:
            out.append(kSize)
            for sizes in substream_sizes:
                for s in sizes[:-1]:  # last size is implied
                    out += u64(s)
        if substream_crcs is not None:
            out.append(kCRC)
            flat = [c for cs in substream_crcs for c in cs]
            # CRCs needed only where folder digest doesn't cover:
            # caller passes explicit list aligned with substreams
            # whose folder has != 1 substream or no digest.
            out.append(1)
            for c in flat:
                out += struct.pack("<I", c)
        out.append(kEnd)
    out.append(kEnd)  # end StreamsInfo
    return bytes(out)


def files_info(entries):
    """entries: list of dicts name, empty_stream(bool),
    empty_file(bool, only if empty_stream), anti(bool),
    attrib(int or None), crc(int or None, for stream files)."""
    out = bytearray()
    out.append(kFilesInfo)
    out += u64(len(entries))
    empty_streams = [e.get("empty_stream", False) for e in entries]
    if any(empty_streams):
        out.append(kEmptyStream)
        body = bool_vec(empty_streams)
        out += u64(len(body))
        out += body
        empties = [e for e in entries if e.get("empty_stream")]
        empty_files = [e.get("empty_file", True) for e in empties]
        if not all(empty_files):
            out.append(kEmptyFile)
            body = bool_vec(empty_files)
            out += u64(len(body))
            out += body
        antis = [e.get("anti", False) for e in empties]
        if any(antis):
            out.append(kAnti)
            body = bool_vec(antis)
            out += u64(len(body))
            out += body
    # Name
    names = b"".join(e["name"].encode("utf-16-le") + b"\x00\x00" for e in entries)
    body = bytes([0]) + names  # external = 0
    out.append(kName)
    out += u64(len(body))
    out += body
    # CRC for files with streams
    stream_crcs = [e.get("crc") for e in entries if not e.get("empty_stream")]
    if stream_crcs and any(c is not None for c in stream_crcs):
        out.append(kCRC)
        if all(c is not None for c in stream_crcs):
            body = bytes([1]) + b"".join(struct.pack("<I", c) for c in stream_crcs)
        else:
            body = bytes([0]) + bool_vec([c is not None for c in stream_crcs])
            body += b"".join(struct.pack("<I", c) for c in stream_crcs if c is not None)
        out += u64(len(body))
        out += body
    # Windows attributes
    attribs = [e.get("attrib") for e in entries]
    if any(a is not None for a in attribs):
        out.append(kWinAttrib)
        if all(a is not None for a in attribs):
            body = bytes([1, 0]) + b"".join(struct.pack("<I", a) for a in attribs)
        else:
            body = bytes([0]) + bool_vec([a is not None for a in attribs])
            body += bytes([0])
            body += b"".join(struct.pack("<I", a) for a in attribs if a is not None)
        out += u64(len(body))
        out += body
    out.append(kEnd)
    return bytes(out)


def archive(packed, header):
    start_header = struct.pack("<Q", len(packed)) + struct.pack("<Q", len(header))
    start_header += struct.pack("<I", crc32(header))
    sig_header = SIG + bytes([0, 4]) + struct.pack("<I", crc32(start_header)) + start_header
    return sig_header + packed + header


def plain_header(folders, entries, substream_counts=None,
                 substream_sizes=None, substream_crcs=None):
    return (bytes([kHeader, kMainStreamsInfo])
            + streams_info(folders, 0, substream_counts, substream_sizes, substream_crcs)
            + files_info(entries)
            + bytes([kEnd]))


def encoded_header_archive(packed, header, coder):
    """Wrap header in an encoded header stream appended after
    packed data. coder: 'copy' | 'lzma1'."""
    if coder == "copy":
        enc = header
        folder = Folder([(CODER_COPY, None, len(header))], enc, len(header),
                        digest=crc32(header))
    else:
        enc = raw_lzma1(header)
        folder = Folder([(CODER_LZMA1, lzma1_props(), len(header))], enc,
                        len(header), digest=crc32(header))
    enc_header = (bytes([kHeader, kEncodedHeader])
                  + streams_info([folder], pack_pos=len(packed)))
    return archive(packed + enc, enc_header)


HELLO = b"Hello, 7z world! " * 40
MANIFEST = b"<kcd_mod><info><modid>cool_mod</modid></info></kcd_mod>"
DATA = bytes(range(256)) * 8
UNICODE_NAME = "Data/über_mod/Readme.txt"

def deflate64_fixed(tokens):
    """Minimal fixed-Huffman Deflate64 stream from tokens:
    ("lit", byte) / ("match", length, distance). Lengths
    over 258 use symbol 285 with 16 extra bits (the
    Deflate64 extension); distances use the 32-symbol
    table. Cross-checked by the deflate64 fixture script
    against unzip; here it only packs HELLO/DATA shapes.
    """
    length_base = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17,
                   19, 23, 27, 31, 35, 43, 51, 59, 67, 83,
                   99, 115, 131, 163, 195, 227]
    length_extra = [0] * 8 + [1] * 4 + [2] * 4 + [3] * 4 \
        + [4] * 4 + [5] * 4
    dist_base = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49,
                 65, 97, 129, 193, 257, 385, 513, 769,
                 1025, 1537, 2049, 3073, 4097, 6145, 8193,
                 12289, 16385, 24577, 32769, 49153]
    dist_extra = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5,
                  6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11,
                  12, 12, 13, 13, 14, 14]
    lit_lengths = [8] * 144 + [9] * 112 + [7] * 24 + [8] * 8

    def codes(lengths):
        counts = [0] * 16
        for ln in lengths:
            counts[ln] += 1
        counts[0] = 0
        nxt = [0] * 16
        code = 0
        for ln in range(1, 16):
            code = (code + counts[ln - 1]) << 1
            nxt[ln] = code
        out = {}
        for sym, ln in enumerate(lengths):
            if ln:
                out[sym] = (nxt[ln], ln)
                nxt[ln] += 1
        return out

    lit_codes = codes(lit_lengths)
    dist_codes = codes([5] * 32)
    out = bytearray()
    buf = cnt = 0

    def bits(value, count):
        nonlocal buf, cnt
        buf |= (value & ((1 << count) - 1)) << cnt
        cnt += count
        while cnt >= 8:
            out.append(buf & 0xFF)
            buf >>= 8
            cnt -= 8

    def code(pair):
        c, ln = pair
        rev = 0
        for i in range(ln):
            rev = (rev << 1) | ((c >> i) & 1)
        bits(rev, ln)

    bits(1, 1)  # final
    bits(1, 2)  # fixed Huffman
    for tok in tokens:
        if tok[0] == "lit":
            code(lit_codes[tok[1]])
        else:
            _, length, dist = tok
            if length > 258:
                code(lit_codes[285])
                bits(length - 3, 16)
            else:
                for i in range(28):
                    if length_base[i] <= length <= \
                            length_base[i] + (1 << length_extra[i]) - 1:
                        code(lit_codes[257 + i])
                        if length_extra[i]:
                            bits(length - length_base[i],
                                 length_extra[i])
                        break
            for i in range(32):
                if dist_base[i] <= dist <= \
                        dist_base[i] + (1 << dist_extra[i]) - 1:
                    code(dist_codes[i])
                    if dist_extra[i]:
                        bits(dist - dist_base[i], dist_extra[i])
                    break
    code(lit_codes[256])
    if cnt:
        out.append(buf & 0xFF)
    return bytes(out)




def x86_exe_payload():
    """Deterministic x86-code-like bytes: real CALL/JMP
    rel32s (forward, backward, repeated targets), false
    positives the mask logic must leave alone, and an
    incomplete E8 in the tail."""
    buf = bytearray(b"MZ" + bytes(58) + b"PE\x00\x00")
    for i in range(48):
        buf += b"\x55\x8b\xec\x83\xec\x10"  # push ebp; mov ebp,esp; sub esp,16
        buf.append(0xE8)
        buf += struct.pack("<i", (i * 37) % 200 - 100)
        buf.append(0xE9)
        buf += struct.pack("<i", -((i * 13) % 80) - 5)
        buf += b"\x90\x90\xcc"
    buf += b"\xe8\x01\x02\x03\x04"      # top byte 0x04: not converted
    buf += b"\xe8\xe8\x10\x00\x00\x00"  # overlapping candidates (mask path)
    buf += b"\xe8\x10\x00\x00"          # close behind the previous candidate
    buf += b"\x0f\x84\x20\x00\x00\x00"  # JZ rel32: not E8/E9, untouched
    buf += b"\xe8\xff\xff\xff\x7f"      # top byte 0x7f: not converted
    buf += b"\xe8\x00\x00\x00\x80"      # top byte 0x80: not converted
    buf += b"\xe8\x00\x00\x00\x00"      # call next instruction
    buf += b"\xe9\xfb\xff\xff\xff"      # jmp to self
    buf += b"\x90\xe8\x10\x00"          # incomplete operand in the tail
    return bytes(buf)


EXE = x86_exe_payload()
BCJ_START = 0xFFFFF000  # near 2^32: converted addresses wrap

# The reference converter must agree with liblzma's x86 BCJ
# filter (encoding) and invert itself (decoding), at both
# the default and a wrapping start offset.
for _start in (0, BCJ_START):
    _converted = bcj_x86_convert(EXE, _start, encoding=True)
    assert _converted != EXE
    assert _converted == liblzma_filtered(EXE, lzma.FILTER_X86, _start)
    assert bcj_x86_convert(_converted, _start, encoding=False) == EXE


def _words_le(words):
    return b"".join(struct.pack("<I", w) for w in words)


def _words_be(words):
    return b"".join(struct.pack(">I", w) for w in words)


def _ia64_payload():
    # BBB template (0x16) bundles; each slot is a branch
    # (major opcode 5, imm20 at bits 13..32).
    out = bytearray()
    for i in range(20):
        slot = (5 << 37) | ((i * 16 & 0xFFFFF) << 13)
        out += (0x16 | (slot << 5) | (slot << 46) | (slot << 87)).to_bytes(16, "little")
    return bytes(out)


# Branch-instruction payloads for the other BCJ variants.
# Filtered bytes come from liblzma (Python stdlib lzma);
# each payload is asserted to actually change under its
# filter, so the fixture exercises the transform.
BCJ_VARIANTS = [
    ("arm", CODER_BCJ_ARM, lzma.FILTER_ARM,
     _words_le([0xEB000010, 0xE1A00000, 0xEBFFFFF0, 0xEB000020] * 20)),
    ("armthumb", CODER_BCJ_ARMTHUMB, lzma.FILTER_ARMTHUMB,
     b"".join(struct.pack("<HH", 0xF000 | (i & 0x3FF), 0xF800 | ((i * 7) & 0x7FF))
              for i in range(40))),
    ("ppc", CODER_BCJ_PPC, lzma.FILTER_POWERPC,
     _words_be([0x48000011, 0x38600000, 0x4BFFFFF1, 0x48000021] * 20)),
    ("ia64", CODER_BCJ_IA64, lzma.FILTER_IA64, _ia64_payload()),
    ("sparc", CODER_BCJ_SPARC, lzma.FILTER_SPARC,
     _words_be([0x40000010, 0x01000000, 0x7FFFFFF0, 0x40000020] * 20)),
]
for _name, _coder, _filter, _payload in BCJ_VARIANTS:
    assert liblzma_filtered(_payload, _filter) != _payload, _name


def entry(name, data=None, **kw):
    e = {"name": name}
    if data is not None:
        e["crc"] = crc32(data)
    e.update(kw)
    return e



# ---- AES-256 reference (encrypt only) ----
# No cryptography/PyCrypto in the sandbox, so this is a
# from-spec FIPS 197 cipher with a computed S-box,
# asserted below against the FIPS 197 Appendix C.3 and
# NIST SP 800-38A CBC-AES256 known answers before any
# fixture is built from it. Key derivation is hashlib
# SHA-256 over the 7z round stream (salt, password in
# UTF-16LE, u64-LE counter), asserted against the same
# vectors aes256_tests.blood pins.

def _gf_mul(a, b):
    acc = 0
    for _ in range(8):
        if b & 1:
            acc ^= a
        hi = a & 0x80
        a = (a << 1) & 0xFF
        if hi:
            a ^= 0x1B
        b >>= 1
    return acc


def _gf_inv(a):
    if a == 0:
        return 0
    result, base, exp = 1, a, 254
    while exp:
        if exp & 1:
            result = _gf_mul(result, base)
        base = _gf_mul(base, base)
        exp >>= 1
    return result


def _rotl8(b, n):
    return ((b << n) | (b >> (8 - n))) & 0xFF


_SBOX = []
for _i in range(256):
    _inv = _gf_inv(_i)
    _SBOX.append(_inv ^ _rotl8(_inv, 1) ^ _rotl8(_inv, 2)
                 ^ _rotl8(_inv, 3) ^ _rotl8(_inv, 4) ^ 0x63)


def aes256_encrypt_block(key, block):
    assert len(key) == 32 and len(block) == 16
    w = list(key)
    rcon = 1
    for word in range(8, 60):
        t = w[(word - 1) * 4:word * 4]
        if word % 8 == 0:
            t = [_SBOX[t[1]] ^ rcon, _SBOX[t[2]],
                 _SBOX[t[3]], _SBOX[t[0]]]
            rcon = _gf_mul(rcon, 2)
        elif word % 8 == 4:
            t = [_SBOX[b] for b in t]
        w += [w[(word - 8) * 4 + i] ^ t[i] for i in range(4)]

    def add_rk(state, rnd):
        return [b ^ w[rnd * 16 + i] for i, b in enumerate(state)]

    def shift_rows(state):
        return [state[r + 4 * ((c + r) % 4)]
                for c in range(4) for r in range(4)]

    def mix_columns(state):
        out = [0] * 16
        for c in range(4):
            a = state[4 * c:4 * c + 4]
            out[4 * c] = _gf_mul(a[0], 2) ^ _gf_mul(a[1], 3) ^ a[2] ^ a[3]
            out[4 * c + 1] = a[0] ^ _gf_mul(a[1], 2) ^ _gf_mul(a[2], 3) ^ a[3]
            out[4 * c + 2] = a[0] ^ a[1] ^ _gf_mul(a[2], 2) ^ _gf_mul(a[3], 3)
            out[4 * c + 3] = _gf_mul(a[0], 3) ^ a[1] ^ a[2] ^ _gf_mul(a[3], 2)
        return out

    state = add_rk(list(block), 0)
    for rnd in range(1, 14):
        state = shift_rows([_SBOX[b] for b in state])
        state = add_rk(mix_columns(state), rnd)
    state = shift_rows([_SBOX[b] for b in state])
    return bytes(add_rk(state, 14))


def aes256_cbc_encrypt(key, iv, data):
    assert len(iv) == 16 and len(data) % 16 == 0
    out = bytearray()
    prev = iv
    for at in range(0, len(data), 16):
        block = bytes(a ^ b for a, b in zip(data[at:at + 16], prev))
        prev = aes256_encrypt_block(key, block)
        out += prev
    return bytes(out)


def aes_derive_key(password, salt, cycles_power):
    sha = hashlib.sha256()
    pw = password.encode("utf-16-le")
    for i in range(1 << cycles_power):
        sha.update(salt)
        sha.update(pw)
        sha.update(struct.pack("<Q", i))
    return sha.digest()


# Known answers: FIPS 197 C.3, NIST SP 800-38A F.2.5,
# and the hashlib KDF vectors aes256_tests.blood pins.
assert aes256_encrypt_block(
    bytes(range(32)), bytes.fromhex("00112233445566778899aabbccddeeff")
).hex() == "8ea2b7ca516745bfeafc49904b496089"
assert aes256_cbc_encrypt(
    bytes.fromhex("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4"),
    bytes(range(16)),
    bytes.fromhex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51"
                  "30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710"),
).hex() == ("f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d"
            "39f23369a9d9bacfa530e26304231461b2eb05e2c39be9fcda6c19078c6a9d1b")
assert aes_derive_key("hunter2", bytes(range(1, 9)), 19).hex() == \
    "74f813b1346518ba6129da3080fb75addcd0261d985d3f989e75899ed1532fc8"

AES_PASSWORD = "hunter2"
AES_SALT = bytes(range(1, 9))       # 8 bytes
AES_IV = bytes(range(0xA0, 0xA8))  # 8 bytes, zero-padded to 16
AES_CYCLES = 19                     # what 7-Zip writes


def aes_props(salt=AES_SALT, iv=AES_IV, cycles=AES_CYCLES):
    """7z AES properties: byte 0 = cycles power plus the
    high bits of salt/IV sizes, byte 1 = salt size high
    nibble / IV size low nibble, then salt, then IV.
    Sizes decode as ((b0>>7)&1)+(b1>>4) and
    ((b0>>6)&1)+(b1&15) (sevenz-rust2)."""
    assert len(salt) <= 16 and len(iv) <= 16
    # A size of 16 is the only one needing b0's high bit
    # (1 + 15); smaller sizes ride entirely in b1.
    b0 = cycles
    salt_hi = len(salt)
    iv_hi = len(iv)
    if salt_hi == 16:
        b0 |= 0x80
        salt_hi = 15
    if iv_hi == 16:
        b0 |= 0x40
        iv_hi = 15
    return bytes([b0, (salt_hi << 4) | iv_hi]) + salt + iv


def aes_encrypt_stream(plain, password=AES_PASSWORD):
    """Zero-pad to a block multiple and CBC-encrypt
    under the derived key, as the 7z AES coder does."""
    key = aes_derive_key(password, AES_SALT, AES_CYCLES)
    iv = AES_IV + bytes(16 - len(AES_IV))
    padded = plain + bytes((-len(plain)) % 16)
    return aes256_cbc_encrypt(key, iv, padded)


fixtures = {}

# 1. Stored (Copy), two files, one folder each + a directory +
#    an empty file. Directory/empty have no stream.
packed = HELLO + MANIFEST
folders = [
    Folder([(CODER_COPY, None, len(HELLO))], HELLO, len(HELLO), digest=crc32(HELLO)),
    Folder([(CODER_COPY, None, len(MANIFEST))], MANIFEST, len(MANIFEST),
           digest=crc32(MANIFEST)),
]
entries = [
    entry("cool_mod/", empty_stream=True, empty_file=False, attrib=0x10),
    entry("cool_mod/hello.txt", HELLO, attrib=0x20),
    entry("cool_mod/mod.manifest", MANIFEST),
    entry("cool_mod/empty.txt", empty_stream=True, empty_file=True),
]
fixtures["stored"] = archive(packed, plain_header(folders, entries))

# 2. LZMA1 solid: two files in one folder, substream info with
#    per-file sizes + CRCs (folder digest present too).
solid = HELLO + DATA
enc = raw_lzma1(solid)
folders = [Folder([(CODER_LZMA1, lzma1_props(), len(solid))], enc, len(solid),
                  digest=crc32(solid))]
entries = [entry("a/hello.txt", HELLO), entry("a/data.bin", DATA)]
fixtures["lzma1_solid"] = archive(
    enc,
    plain_header(folders, entries, substream_counts=[2],
                 substream_sizes=[[len(HELLO), len(DATA)]],
                 substream_crcs=[[crc32(HELLO), crc32(DATA)]]))

# 3. LZMA1 with end marker, single file, no folder digest,
#    no substream info (file CRC in FilesInfo only).
enc = raw_lzma1_marker(HELLO)
folders = [Folder([(CODER_LZMA1, lzma1_props(), len(HELLO))], enc, len(HELLO))]
entries = [entry("hello.txt", HELLO)]
fixtures["lzma1_marker"] = archive(enc, plain_header(folders, entries))

# 4. LZMA2 single file.
enc = raw_lzma2(DATA)
folders = [Folder([(CODER_LZMA2, lzma2_prop(1 << 20), len(DATA))], enc,
                  len(DATA), digest=crc32(DATA))]
entries = [entry("data.bin", DATA)]
fixtures["lzma2"] = archive(enc, plain_header(folders, entries))

# 5. Delta + LZMA1 chain (encoding order: Delta first).
enc = raw_delta_lzma1(DATA, dist=4)
folders = [Folder([(CODER_DELTA, bytes([3]), len(DATA)),
                   (CODER_LZMA1, lzma1_props(), len(DATA))],
                  enc, len(DATA), digest=crc32(DATA))]
entries = [entry("data.bin", DATA)]
fixtures["delta_lzma1"] = archive(enc, plain_header(folders, entries))

# 6. Encoded header (LZMA1) over an LZMA1 solid archive: the
#    shape real 7-Zip writes by default (header compression on).
solid = MANIFEST + HELLO
enc = raw_lzma1(solid)
folders = [Folder([(CODER_LZMA1, lzma1_props(), len(solid))], enc, len(solid),
                  digest=crc32(solid))]
entries = [entry("cool_mod/mod.manifest", MANIFEST),
           entry("cool_mod/hello.txt", HELLO)]
header = (bytes([kHeader, kMainStreamsInfo])
          + streams_info(folders, 0, [2],
                         [[len(MANIFEST), len(HELLO)]],
                         [[crc32(MANIFEST), crc32(HELLO)]])
          + files_info(entries) + bytes([kEnd]))
fixtures["encoded_header_lzma1"] = encoded_header_archive(enc, header, "lzma1")

# 7. Encoded header via Copy + unicode name + symlink attribute
#    (unix mode symlink in high half) + anti item.
packed = HELLO
folders = [Folder([(CODER_COPY, None, len(HELLO))], HELLO, len(HELLO),
                  digest=crc32(HELLO))]
entries = [
    entry(UNICODE_NAME, HELLO),
    entry("link.txt", empty_stream=True, empty_file=True,
          attrib=(0o120777 << 16)),
    entry("gone.txt", empty_stream=True, empty_file=False, anti=True),
]
header = plain_header(folders, entries)
fixtures["encoded_header_copy"] = encoded_header_archive(packed, header, "copy")

# 7b. BCJ x86 + LZMA1: the exe-in-archive shape. Packed
#     bytes are LZMA1 over the reference-converted payload.
enc = raw_lzma1(bcj_x86_convert(EXE, 0, encoding=True))
folders = [Folder([(CODER_BCJ_X86, None, len(EXE)),
                   (CODER_LZMA1, lzma1_props(), len(EXE))],
                  enc, len(EXE), digest=crc32(EXE))]
entries = [entry("cool_mod/tool.exe", EXE)]
fixtures["bcj_x86_lzma1"] = archive(enc, plain_header(folders, entries))

# 7c. BCJ x86 with a 4-byte start-offset property near
#     2^32, so converted addresses wrap.
enc = raw_lzma1(bcj_x86_convert(EXE, BCJ_START, encoding=True))
folders = [Folder([(CODER_BCJ_X86, struct.pack("<I", BCJ_START), len(EXE)),
                   (CODER_LZMA1, lzma1_props(), len(EXE))],
                  enc, len(EXE), digest=crc32(EXE))]
entries = [entry("cool_mod/tool.exe", EXE)]
fixtures["bcj_x86_start_offset"] = archive(enc, plain_header(folders, entries))

# 7d. BCJ x86 as the only coder: packed bytes are the
#     converted payload itself (size-preserving chain).
packed = bcj_x86_convert(EXE, 0, encoding=True)
folders = [Folder([(CODER_BCJ_X86, None, len(EXE))], packed, len(EXE),
                  digest=crc32(EXE))]
entries = [entry("cool_mod/tool.exe", EXE)]
fixtures["bcj_x86_only"] = archive(packed, plain_header(folders, entries))

# 7e. Other BCJ variants + LZMA1, packed via liblzma's
#     filter chain (same transform 7-Zip's Bra converters
#     apply; the x86 member is cross-checked above).
for name, coder, filter_id, payload in BCJ_VARIANTS:
    enc = raw_bcj_lzma1(payload, filter_id)
    folders = [Folder([(coder, None, len(payload)),
                       (CODER_LZMA1, lzma1_props(), len(payload))],
                      enc, len(payload), digest=crc32(payload))]
    entries = [entry(f"bin/tool.{name}", payload)]
    fixtures[f"bcj_{name}_lzma1"] = archive(enc, plain_header(folders, entries))

# 7f. BCJ with malformed properties: 3 property bytes for
#     x86 (only 0 or 4 are legal), and a misaligned ARM
#     start offset. Packed bytes are junk; refusal must be
#     a clean malformed-properties error, not a decode.
for name, coder, props in [
    ("bcj_bad_props", CODER_BCJ_X86, b"\x01\x02\x03"),
    ("bcj_misaligned_start", CODER_BCJ_ARM, struct.pack("<I", 2)),
]:
    junk = b"\xde\xad\xbe\xef" * 8
    # BCJ as the only coder, so the property check is the
    # first thing decoding reaches.
    folders = [Folder([(coder, props, len(HELLO))], junk, len(HELLO))]
    entries = [entry("hello.txt", HELLO)]
    fixtures[name] = archive(junk, plain_header(folders, entries))

# 7g. BZip2 coder: packed bytes are a standard bzip2
#     stream (what sevenz-rust2 feeds to libbz2), alone,
#     solid over two files, and behind a Delta filter
#     (encoding order: Delta first, then BZip2).
enc = bz2.compress(HELLO, 9)
folders = [Folder([(CODER_BZIP2, None, len(HELLO))], enc, len(HELLO),
                  digest=crc32(HELLO))]
entries = [entry("hello.txt", HELLO)]
fixtures["bzip2"] = archive(enc, plain_header(folders, entries))

solid = HELLO + DATA
enc = bz2.compress(solid, 9)
folders = [Folder([(CODER_BZIP2, None, len(solid))], enc, len(solid),
                  digest=crc32(solid))]
entries = [entry("a/hello.txt", HELLO), entry("a/data.bin", DATA)]
fixtures["bzip2_solid"] = archive(
    enc,
    plain_header(folders, entries, substream_counts=[2],
                 substream_sizes=[[len(HELLO), len(DATA)]],
                 substream_crcs=[[crc32(HELLO), crc32(DATA)]]))

delta = bytearray(DATA)
for i in range(len(DATA) - 1, 3, -1):
    delta[i] = (DATA[i] - DATA[i - 4]) & 0xFF
enc = bz2.compress(bytes(delta), 9)
folders = [Folder([(CODER_DELTA, bytes([3]), len(DATA)),
                   (CODER_BZIP2, None, len(DATA))],
                  enc, len(DATA), digest=crc32(DATA))]
entries = [entry("data.bin", DATA)]
fixtures["delta_bzip2"] = archive(enc, plain_header(folders, entries))


# 7h. AES-256 + LZMA1 (encoding order: LZMA1, then AES
#     over the zero-padded LZMA stream), solid over two
#     files. Password "hunter2", cycles power 19.
solid = HELLO + DATA
enc_lzma = raw_lzma1(solid)
enc = aes_encrypt_stream(enc_lzma)
folders = [Folder([(CODER_LZMA1, lzma1_props(), len(solid)),
                   (CODER_AES, aes_props(), len(enc_lzma))],
                  enc, len(solid), digest=crc32(solid))]
entries = [entry("a/hello.txt", HELLO), entry("a/data.bin", DATA)]
fixtures["aes_lzma1_solid"] = archive(
    enc,
    plain_header(folders, entries, substream_counts=[2],
                 substream_sizes=[[len(HELLO), len(DATA)]],
                 substream_crcs=[[crc32(HELLO), crc32(DATA)]]))

# 7i. AES-256 over Copy (no compression): wrong-password
#     garbage is caught by the folder digest / file CRC.
solid = HELLO + DATA
enc = aes_encrypt_stream(solid)
folders = [Folder([(CODER_COPY, None, len(solid)),
                   (CODER_AES, aes_props(), len(solid))],
                  enc, len(solid), digest=crc32(solid))]
entries = [entry("a/hello.txt", HELLO), entry("a/data.bin", DATA)]
fixtures["aes_copy_solid"] = archive(
    enc,
    plain_header(folders, entries, substream_counts=[2],
                 substream_sizes=[[len(HELLO), len(DATA)]],
                 substream_crcs=[[crc32(HELLO), crc32(DATA)]]))

# 7j. Encrypted header (7-Zip "encrypt file names"): the
#     encoded-header folder is LZMA1 then AES, and the
#     file folder inside is AES+LZMA1 too, so listing
#     itself needs the password.
solid = MANIFEST + HELLO
enc_lzma = raw_lzma1(solid)
enc = aes_encrypt_stream(enc_lzma)
folders = [Folder([(CODER_LZMA1, lzma1_props(), len(solid)),
                   (CODER_AES, aes_props(), len(enc_lzma))],
                  enc, len(solid), digest=crc32(solid))]
entries = [entry("cool_mod/mod.manifest", MANIFEST),
           entry("cool_mod/hello.txt", HELLO)]
header = (bytes([kHeader, kMainStreamsInfo])
          + streams_info(folders, 0, [2],
                         [[len(MANIFEST), len(HELLO)]],
                         [[crc32(MANIFEST), crc32(HELLO)]])
          + files_info(entries) + bytes([kEnd]))
header_lzma = raw_lzma1(header)
header_enc = aes_encrypt_stream(header_lzma)
header_folder = Folder(
    [(CODER_LZMA1, lzma1_props(), len(header)),
     (CODER_AES, aes_props(), len(header_lzma))],
    header_enc, len(header), digest=crc32(header))
enc_header = (bytes([kHeader, kEncodedHeader])
              + streams_info([header_folder], pack_pos=len(enc)))
fixtures["aes_encoded_header"] = archive(enc + header_enc, enc_header)

# 8. Unsupported coders: BCJ2, PPMd. Packed
#    bytes are junk; refusal must name the coder before any
#    decode attempt. Listing must still work.
for name, chain in [
    ("bcj2", [(CODER_BCJ2, None, len(HELLO))]),
    ("ppmd", [(CODER_PPMD, b"\x20\x00\x00\x00\x00", len(HELLO))]),
]:
    junk = b"\xde\xad\xbe\xef" * 8
    folders = [Folder(chain, junk, len(HELLO))]
    entries = [entry("hello.txt", HELLO)]
    fixtures[f"unsupported_{name}"] = archive(junk, plain_header(folders, entries))

# 9. CRC mismatch: stored file whose packed byte is flipped
#    after CRCs were computed (no folder digest, file CRC set).
bad = bytearray(HELLO)
bad[10] ^= 0xFF
folders = [Folder([(CODER_COPY, None, len(HELLO))], bytes(bad), len(HELLO))]
entries = [entry("hello.txt", HELLO)]
fixtures["crc_mismatch"] = archive(bytes(bad), plain_header(folders, entries))

# 10. Header CRC mismatch: flip a header byte post-build.
good = fixtures["stored"]
bad = bytearray(good)
bad[-5] ^= 0xFF
fixtures["header_crc_mismatch"] = bytes(bad)

# 11. Truncated: cut the LZMA1 solid archive mid-packed-stream
#     (header intact at the end is gone too) and a variant cut
#     inside the header.
fixtures["truncated"] = fixtures["lzma1_solid"][:40]
fixtures["truncated_header"] = fixtures["stored"][:-10]

# 11b. Deflate coder (raw deflate stream).
comp = zlib.compressobj(9, zlib.DEFLATED, -15)
enc = comp.compress(HELLO) + comp.flush()
folders = [Folder([(b"\x04\x01\x08", None, len(HELLO))], enc, len(HELLO),
                  digest=crc32(HELLO))]
entries = [entry("hello.txt", HELLO)]
fixtures["deflate"] = archive(enc, plain_header(folders, entries))

# 11c. Deflate64 coder: fixed block whose match length
#      (663) only symbol 285's 16 extra bits can express,
#      alone and solid over two files.
enc = deflate64_fixed([("lit", b) for b in HELLO[:17]]
                      + [("match", len(HELLO) - 17, 17)])
folders = [Folder([(CODER_DEFLATE64, None, len(HELLO))], enc,
                  len(HELLO), digest=crc32(HELLO))]
entries = [entry("hello.txt", HELLO)]
fixtures["deflate64"] = archive(enc, plain_header(folders, entries))

solid = HELLO + DATA
enc = deflate64_fixed(
    [("lit", b) for b in HELLO[:17]]
    + [("match", len(HELLO) - 17, 17)]
    + [("lit", b) for b in range(256)]
    + [("match", len(DATA) - 256, 256)])
folders = [Folder([(CODER_DEFLATE64, None, len(solid))], enc,
                  len(solid), digest=crc32(solid))]
entries = [entry("a/hello.txt", HELLO), entry("a/data.bin", DATA)]
fixtures["deflate64_solid"] = archive(
    enc,
    plain_header(folders, entries, substream_counts=[2],
                 substream_sizes=[[len(HELLO), len(DATA)]],
                 substream_crcs=[[crc32(HELLO), crc32(DATA)]]))

# 12. Empty archive: header with no streams/files info.
fixtures["empty"] = archive(b"", bytes([kHeader, kEnd]))

# 13. No FilesInfo CRCs at all + no folder digest: extraction
#     succeeds unverified (CRC absence is legal).
enc = raw_lzma2(HELLO)
folders = [Folder([(CODER_LZMA2, lzma2_prop(1 << 20), len(HELLO))], enc, len(HELLO))]
entries = [{"name": "hello.txt"}]
fixtures["no_crc"] = archive(enc, plain_header(folders, entries))


def blood_bytes(data):
    lines = []
    for i in range(0, len(data), 16):
        chunk = data[i:i + 16]
        lines.append("        " + ", ".join(f"0x{b:02x}" for b in chunk) + ",")
    return "\n".join(lines)


out = ["""/// Generated .7z fixtures — do not edit by hand.
/// Regenerate with `python3 scripts/make-sevenz-fixtures.py`
/// (hand-crafted 7z container; LZMA1/LZMA2/Delta/BCJ
/// payloads from Python stdlib lzma plus a reference BCJ
/// x86 converter cross-checked against liblzma, BZip2
/// payloads from Python stdlib bz2, AES-256 payloads
/// from the reference cipher below asserted against
/// FIPS 197 / NIST SP 800-38A vectors with hashlib
/// key derivation; no py7zr in the sandbox).
namespace modforge_parse.archive.sevenz_fixtures
"""]
for name, data in fixtures.items():
    out.append(f"""
pub fn {name}() -> Vec<u8> {{
    [
{blood_bytes(data)}
    ]
}}
""")

# Expected contents, shared by tests.
expected = [("hello", HELLO), ("manifest", MANIFEST), ("data", DATA), ("exe", EXE)]
expected += [(f"bcj_{name}", payload) for name, _c, _f, payload in BCJ_VARIANTS]
for name, data in expected:
    out.append(f"""
pub fn expected_{name}() -> Vec<u8> {{
    [
{blood_bytes(data)}
    ]
}}
""")

dest = Path(__file__).resolve().parent.parent / "sevenz_fixtures.blood"
dest.write_text("\n".join(out))
for name, data in fixtures.items():
    print(f"{name}: {len(data)} bytes")
print(f"wrote {dest}")
