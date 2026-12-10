# SPDX-License-Identifier: MPL-2.0
"""Read the generated x86 shim DLLs shipped in the pinned source archive."""
from struct import unpack_from


class PE32:
    def __init__(self, image):
        self.image = image
        nt = self.dword(0x3c)
        self.opt = nt + 24
        assert image[:2] == b"MZ" and image[nt:nt + 4] == b"PE\0\0"
        assert self.word(nt + 4) == 0x14c and self.word(self.opt) == 0x10b
        self.base = self.dword(self.opt + 28)
        self.sections = []
        for i in range(self.word(nt + 6)):
            p = self.opt + self.word(nt + 20) + 40 * i
            self.sections.append(unpack_from("<III", image, p + 12))  # RVA, raw size, offset

    def word(self, p):
        return unpack_from("<H", self.image, p)[0]

    def dword(self, p):
        return unpack_from("<I", self.image, p)[0]

    def offset(self, rva):
        for base, size, raw in self.sections:
            if base <= rva < base + size:
                return raw + rva - base
        raise ValueError(f"unmapped RVA {rva:#x}")

    def cstr(self, p):
        return self.image[p:self.image.index(0, p)].decode("ascii")

    def exports(self):
        directory = self.offset(self.dword(self.opt + 96))
        ordinal_base, nfunc, nname, eat, names, ords = unpack_from("<6I", self.image, directory + 16)
        for i in range(nname):
            index = self.word(self.offset(ords) + 2 * i)
            assert index < nfunc
            rva = self.dword(self.offset(eat) + 4 * index)
            name = self.cstr(self.offset(self.dword(self.offset(names) + i * 4)))
            yield rva, name, ordinal_base + index


def export_thunks(image):
    """Return actual PE exports that call the retrowin32 dispatcher, in code order."""
    pe = PE32(image)
    if not pe.dword(pe.opt + 104):
        return []
    descriptor = pe.offset(pe.dword(pe.opt + 104))
    slots = set()
    while pe.dword(descriptor + 12):
        if pe.cstr(pe.offset(pe.dword(descriptor + 12))).lower() == "retrowin32.dll":
            first = pe.dword(descriptor + 16)
            lookup = pe.offset(pe.dword(descriptor) or first)
            index = 0
            while (symbol := pe.dword(lookup + index * 4)):
                if not symbol & 0x80000000 and pe.cstr(pe.offset(symbol) + 2) == "retrowin32_syscall":
                    slots.add(pe.base + first + 4 * index)
                index += 1
        descriptor += 20
    assert len(slots) == 1
    thunks = []
    for rva, name, ordinal in pe.exports():
        p = pe.offset(rva)
        if image[p:p + 2] != b"\xff\x15" or pe.dword(p + 2) not in slots:
            continue
        ret = image[p + 6]
        assert ret in (0xc3, 0xc2), hex(rva)
        thunks.append((rva, name, ordinal, 0 if ret == 0xc3 else pe.word(p + 7)))
    return sorted(thunks)
