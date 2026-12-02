#!/usr/bin/env python3
"""Extrai ExeFS e RomFS de um .3ds decriptado (NCCH NoCrypto). Idempotente."""
import struct, sys, pathlib
rom = pathlib.Path(sys.argv[1]); out = pathlib.Path(sys.argv[2])
d = rom.open('rb')
def rd(o, n): d.seek(o); return d.read(n)
ncsd = rd(0, 0x200)
assert ncsd[0x100:0x104] == b'NCSD'
off, size = struct.unpack('<II', ncsd[0x120:0x128])  # partição 0, em unidades de 0x200
base = off * 0x200
h = rd(base, 0x200); assert h[0x100:0x104] == b'NCCH'
assert h[0x18F] & 4, 'ROM criptografada'
exefs_off, exefs_sz = struct.unpack('<II', h[0x1A0:0x1A8])
romfs_off, romfs_sz = struct.unpack('<II', h[0x1B0:0x1B8])
# ExeFS
ex = out/'exefs'; ex.mkdir(parents=True, exist_ok=True)
eb = base + exefs_off*0x200
hdr = rd(eb, 0x200)
for i in range(10):
    name = hdr[i*16:i*16+8].rstrip(b'\0').decode()
    o, s = struct.unpack('<II', hdr[i*16+8:i*16+16])
    if name: (ex/name.strip('.')).write_bytes(rd(eb+0x200+o, s))
# RomFS (IVFC: nível 3 começa em 0x1000 normalmente)
rb = base + romfs_off*0x200
ivfc = rd(rb, 0x60)
assert ivfc[:4] == b'IVFC'
l3_off = struct.unpack('<Q', ivfc[0x24:0x2C])[0]
lvl3 = ((0x60 + struct.unpack('<I', ivfc[8:12])[0] + 0xFFF) // 0x1000) * 0x1000
l3 = rb + lvl3
H = rd(l3, 0x28)
_, _, dm_off, dm_sz, _, _, fm_off, fm_sz, fdata = struct.unpack('<IIIIIIIII', H[4:0x28])
dm = rd(l3+dm_off, dm_sz); fm = rd(l3+fm_off, fm_sz)
def dname(o):
    p, sib, ch, fi, nxt, nl = struct.unpack('<IIIIII', dm[o:o+24])
    return p, sib, ch, fi, nl, dm[o+24:o+24+nl].decode('utf-16le')
def walk(doff, path):
    p, sib, ch, fi, nl, nm = dname(doff)
    here = path/nm if doff else path
    here.mkdir(parents=True, exist_ok=True)
    f = fi
    while f != 0xFFFFFFFF:
        _, fsib, dataoff, datasz, _, fnl = struct.unpack('<IIQQII', fm[f:f+32])
        fname = fm[f+32:f+32+fnl].decode('utf-16le')
        t = here/fname
        if not (t.exists() and t.stat().st_size == datasz):
            t.write_bytes(rd(l3+fdata+dataoff, datasz))
        f = fsib
    c = ch
    while c != 0xFFFFFFFF:
        walk(c, here); c = dname(c)[1]
walk(0, out/'romfs')
print('ok')
