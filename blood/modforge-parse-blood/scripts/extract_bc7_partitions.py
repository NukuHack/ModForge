#!/usr/bin/env python3
"""Extract BC7 partition tables from bcdec_rs source into Blood.

Usage: extract_bc7_partitions.py <bcdec_rs lib.rs> > bc7_partitions.blood
The tables are the BPTC spec partition sets (subset index per texel,
fix-up texels flagged with 0x80), as tabulated in bcdec_rs (MIT).
"""
import re, sys
src = open(sys.argv[1]).read()
start = src.index('static PARTITION_SETS: [[[[u8; 4]; 4]; 64]; 2]')
end = src.index('let a_weight2')
body = src[start:end]
# rows like [[128, 0, 1, 1], [0, 0, 1, 1], ...] //  0
rows = re.findall(r'\[\[([\d, ]+)\], \[([\d, ]+)\], \[([\d, ]+)\], \[([\d, ]+)\]\]', body)
assert len(rows) == 128, len(rows)
def flat(rs):
    vals = []
    for r in rs:
        for part in r:
            vals += [int(v) for v in part.split(',')]
    assert len(vals) == 64 * 16
    return vals
print('''/// BC7 partition sets: subset index per texel for the
/// 64 two-subset and 64 three-subset shapes, row-major
/// 4x4 per shape. Fix-up (anchor) texels carry the
/// 0x80 flag: their index is stored with one bit less.
/// Spec tables (BPTC), extracted from bcdec_rs 0.2.1
/// (MIT) by scripts/extract_bc7_partitions.py — do not
/// edit by hand.
namespace modforge_parse.tex.bc
''')
for name, rs in [('PARTITIONS_2', rows[:64]), ('PARTITIONS_3', rows[64:])]:
    vals = flat(rs)
    print(f'priv const {name}: [u8; 1024] = [')
    for i in range(0, 1024, 16):
        print('    ' + ', '.join(str(v) for v in vals[i:i+16]) + ',')
    print(']\n')
