"""Sonda BLZ reversa para o ExeFS code local; saída usada no Ghidra."""
from pathlib import Path

source = Path("extraido/exefs/code").read_bytes()
footer = int.from_bytes(source[-8:-4], "little")
extra = int.from_bytes(source[-4:], "little")
start = len(source) - (footer & 0xFFFFFF)
index = len(source) - (footer >> 24)
out = bytearray(len(source) + extra)
out[:len(source)] = source
position = len(out)

while index > start:
    flags = out[index - 1]
    index -= 1
    for bit in range(7, -1, -1):
        if index <= start:
            break
        if flags & (1 << bit):
            index -= 2
            segment = out[index] | (out[index + 1] << 8)
            length = (segment >> 12) + 3
            distance = (segment & 0xFFF) + 3
            for _ in range(length):
                position -= 1
                out[position] = out[position + distance]
        else:
            index -= 1
            position -= 1
            out[position] = out[index]

assert start == index == position == 120
assert len(out) == 4_059_136
assert out[:120] == source[:120]
path = Path("ferramentas/prototipos/code_decompressed.bin")
path.write_bytes(out)
print(f"{path}: {len(out)} bytes")
