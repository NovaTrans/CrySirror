#!/usr/bin/env python3
"""Cross-check a local retail ELF's particle/fog post categories against its post.pak.

No graphics or game data are bundled. The numeric PPU VAs below apply only to
the known BCAS20097 EBOOT hash. Input PAK is the uncompressed pages file from
the same ship archive, not a third-party texture dump. This audits resolution
of static techniques; it does not say which variant a given frame executed.
"""
from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import struct

from audit_nd_render_graph import EXPECTED

class PAK:
    def __init__(self, path):
        self.b = bytearray(path.read_bytes())
        pages = [self.u32(44+12*i) for i in range(self.u32(16))]
        if not pages:
            raise ValueError("no package pages")
        self.items = {}
        for st in pages:
            for i in range(self.u32(st+12)):
                at = st + self.u32(st+24+16*i)
                self.items.setdefault(self.text(st+self.u32(at+12)), []).append(at+32)
        toc = self.u32(28)
        reloc = self.u32(toc+4)
        count = sum(self.u32(toc+12*i+8) for i in range(self.u32(24)))
        self.pointers = {}
        for i in range(count):
            src,dst,offset = struct.unpack_from(">HHI", self.b, reloc+8*i)
            slot = pages[src]+offset
            target = pages[dst]+self.u32(slot)
            if not (0 <= target <= len(self.b)):
                raise ValueError("invalid relocated address")
            self.pointers[slot] = target
        for slot,target in self.pointers.items():
            struct.pack_into(">I", self.b, slot,target)
    def u32(self, pos): return struct.unpack_from(">I", self.b, pos)[0]
    def u16(self, pos): return struct.unpack_from(">H", self.b, pos)[0]
    def text(self, pos): return bytes(self.b[pos:self.b.index(0,pos)]).decode("ascii")
    def techniques(self):
        t, = self.items["MATERIAL_TABLE_1"]
        names=[self.text(self.u32(self.u32(self.u32(t+36)+i*4)+4))
               for i in range(self.u32(t+16))]
        found={}
        for m,p in self.pointers.items():
            if self.b[p:p+12] != b"levels/post/" or m+16 not in self.pointers or not 0 < self.u32(m+12)<512:
                continue
            for j in range(self.u32(m+12)):
                ps=self.u32(self.u32(m+16)+4*j);idx=self.u16(ps+10); data=self.u32(ps+16)
                found[idx]=(names[idx],self.u16(data),self.u16(data+2),self.u16(data+32))
        return found

def sid(name):
    value=0
    for c in name.lower().encode("ascii"):
        value ^= c<<24
        for _ in range(8):
            value = ((value<<1)^(0x04c11db7 if value&0x80000000 else 0)) & 0xffffffff
    return value

def decode(elf,pak,selected=(37,*range(77,85),176,177)):
    e=elf.read_bytes()
    if sha256(e).hexdigest()!=EXPECTED:
        raise ValueError("not the supported retail EBOOT build")
    g=lambda fmt,at:struct.unpack_from(">"+fmt,e,at)
    start=g("Q",32)[0];stride,num=g("HH",54)
    loads = [g("IIQQQQQQ",start+i*stride) for i in range(num)]
    def word(va):
        o=next(r[2]+va-r[3] for r in loads if r[0]==1 and r[3]<=va<=r[3]+r[5]-4)
        return g("I",o)[0]
    toc=word(0xe107dc);base=word(toc-32656)
    hash_to_enum={word(base+8*i):word(base+8*i+4) for i in range(237)}
    regs={};categories={}
    # Initialization block: immediate category selectors stored into map[r9].
    for addr in range(0x784480,0x784a7c,4):
        w=word(addr);op=w>>26;rt=w>>21&31;ra=w>>16&31;imm=w&65535
        if op==14 and ra==0:regs[rt]=imm
        if op==36 and ra==9 and rt in regs and imm%4==0:categories[imm//4]=regs[rt]
    techniques=PAK(pak).techniques()
    enum_to_tech={hash_to_enum[sid(t[0])]:(i,*t) for i,t in techniques.items() if sid(t[0]) in hash_to_enum}
    for cat in selected:
        i,name,fp,vp,flags=enum_to_tech[categories[cat]]
        print(f"{cat:3}  {i:3}  FP{fp:3}  VP{vp:3}  {flags:04x}  {name}")

if __name__=="__main__":
    ap=ArgumentParser(description=__doc__)
    ap.add_argument("elf",type=Path);ap.add_argument("post_pak",type=Path)
    ap.add_argument("--category", action="append", type=int, help="repeat to select explicit pipeline categories")
    args=ap.parse_args()
    if args.category:
        decode(args.elf,args.post_pak,args.category)
    else:
        decode(args.elf,args.post_pak)
