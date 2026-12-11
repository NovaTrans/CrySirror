#!/usr/bin/env python3
"""Print scoped, static BCAS20097 render call sites / TOC label references.
No IDA database, shipped game bytes, network or GPU needed besides the user's
own unpacked PS3 EBOOT. A label load is NOT evidence a frame executes a pass.
A BL is a direct call site, not a both-branches unconditional execution trace.
"""
import argparse
import hashlib
from pathlib import Path
import struct

EXPECTED="dc31f822fc68e31f1afc2b99f77b389faacbdb5c7066fa203373cb877d43c8dd"
# Selected retail subroutine start:end VAs, not all of the renderer.
FUN={0x69550:0x69674,0x6af08:0x6b0a8,0x6b0a8:0x6b2b8,0x6b2b8:0x6c114,0x6c118:0x6c360,0x6c360:0x6da8c,0x6dcc0:0x6e7c0,0x6fb38:0x706b0,0x726b9c:0x726bbc,0x755ae0:0x756634,0x764148:0x764160,0x77cc60:0x77da48,0x781788:0x781c48,0x782ff0:0x783a34,0x784fe0:0x7850e4,0x797500:0x7978ec,0x798250:0x7983e4,0x798910:0x798b80,0x7a4350:0x7a4530,0x7a4780:0x7a50b8,0x7a50b8:0x7a5218,0x7a57f0:0x7a5cbc,0x7a6870:0x7a6a1c,0x7a6da8:0x7a6f08,0x7a89b0:0x7a9794,0x7a9798:0x7a9e90,0x7a9e90:0x7ab05c,0x85bdf0:0x85c658,0x85ccf8:0x85cd84,0x8a57e8:0x8a625c}
def inspect(path):
    blob=path.read_bytes()
    sha=hashlib.sha256(blob).hexdigest()
    if sha!=EXPECTED: raise ValueError(f"not supported BCAS20097 EBOOT (sha256 {sha}); VAs not portable")
    def u(n,i): return int.from_bytes(blob[i:i+n],"big")
    regions=[]
    for i in range(u(2,56)):
        p=u(8,32)+u(2,54)*i
        if u(4,p)==1:regions.append((u(8,p+8),u(8,p+16),u(8,p+32)))
    def offset(v):
        return next((o+v-a for o,a,n in regions if a<=v<a+n),None)
    def word(a):
        o=offset(a)
        return u(4,o)if o is not None else None
    def label(v):
        o=offset(v)
        if o is None:return None
        end=blob.find(b"\0",o,o+160)
        if end<o+3:return None
        s=blob[o:end]
        if not all(32<=x<127 for x in s) or not any(65<=x<=90 or 97<=x<=122 for x in s):return None
        return s.decode()
    print(f"EBOOT {sha}; static direct calls + TOC-backed label loads; no execution claims")
    for start,end in FUN.items():
        regs={2:0xe17d38}
        for pc in range(start,end,4):
            w=word(pc);op=w>>26;d=(w>>21)&31;a=(w>>16)&31;im=w&65535
            im-=65536*(im>=32768)
            if op==18 and w&1 and not w&2:
                disp=w&0x3fffffc
                target=pc+disp-(0x4000000 if disp&0x2000000 else 0)
                if target in FUN:print(f"{start:08x}  {pc:08x}  BL      {target:08x}")
            elif op==32:
                at=regs.get(a);regs.pop(d,None)
                if at is None:continue
                v=word(at+im)
                if v is None:continue
                if 0xd73000<=v<=0xe31000:regs[d]=v
                s=label(v)
                if s: print(f"{start:08x}  {pc:08x}  LABEL   {s}")
            elif op==14:
                v=regs.get(a);regs.pop(d,None)
                if v is not None:regs[d]=v+im
            elif op==31 and (w>>1)&1023==444:
                if d==(w>>11)&31:
                    if d in regs:regs[a]=regs[d]
                    else:regs.pop(a,None)
            elif op in (7,8,12,13,15):regs.pop(d,None)
            elif op in (24,25,26,27,28,29):regs.pop(a,None)
if __name__=="__main__":
    ap=argparse.ArgumentParser(description=__doc__);ap.add_argument("eboot",type=Path)
    inspect(ap.parse_args().eboot)
