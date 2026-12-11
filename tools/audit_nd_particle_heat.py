#!/usr/bin/env python3
"""Check the standalone original heat consumer and its authored viewport constant.

Usage: audit_nd_particle_heat.py <decompressed local BCAS20097 post.pak>
Only the scalar facts in this decoder are shipped, not retail microcode.
The package's available standalone/fused techniques are not evidence of which
one a particular original frame dispatched.
"""
from argparse import ArgumentParser
from pathlib import Path
import struct
from audit_nd_particle_post import PAK

def audit(path):
    p = PAK(path)
    table, = p.items["MATERIAL_TABLE_1"]
    shader_table = p.u32(table+28)
    selected = {}
    for k in range(p.u32(table+12)):
        mat = p.u32(p.u32(table+32)+4*k)
        if p.text(p.u32(mat)).lower() != "levels/post/post-processing/default":
            continue
        for j in range(p.u32(mat+12)):
            ps = p.u32(p.u32(mat+16)+4*j)
            idx = p.u16(ps+10)
            name = p.text(p.u32(p.u32(p.u32(table+36)+4*idx)+4))
            if name not in {"distortion", "srcdofblurtonemapbloomtintdistortioncombo"}:
                continue
            d = p.u32(ps+16)
            fpidx = p.u16(d)
            fp = p.u32(shader_table+16*fpidx+12)
            code = fp+p.u32(fp+16)
            def words(at):
                return tuple(((v<<16)&0xffffffff)|(v>>16)
                             for v in struct.unpack_from(">IIII",p.b,code+at))
            def info(at):
                w = words(at)[0]
                return (w>>24&63, w>>17&15, w>>9&15)
            def src(w):
                return w & 3, (w >> 2)&63, bool((w>>8)&1), tuple((w>>(9+2*i))&3 for i in range(4)), bool((w>>17)&1)
            def dst(w):
                return (w>>1)&63, bool(w>>7&1)
            # TEX T6.xy / MAD on the original scene UV, same in both programs.
            assert info(0)[0] == 1
            assert info(16) == (0x17,6,0b0011)
            assert info(32)[0] == 4
            mov, tex, mad = (words(i) for i in (0,16,32))
            assert (mov[0]>>13)&15 == 4 and src(mov[1])[0] == 1
            assert (tex[0]>>13)&15 == 4 and src(tex[1])[0] == 1
            texreg,dotreg,uvreg = src(mad[1]),src(mad[2]),src(mad[3])
            assert texreg[0] == 0 and texreg[1:3] == dst(tex[0]) and not texreg[4]
            assert dotreg[0] == 2 and not dotreg[4]
            assert uvreg[0] == 0 and uvreg[1:3] == dst(mov[0]) and not uvreg[4]
            lanes=[i for i in range(4) if mad[0]>>(9+i)&1]
            assert [texreg[3][i] for i in lanes] == [0,1]
            assert [dotreg[3][i] for i in lanes] == [0,1]
            assert [uvreg[3][i] for i in lanes] == [2,3]
            # Both materials patch these bytes from the same named screen parameter.
            named=[]
            for i in range(p.u16(d+10)):
                r=p.u32(d+20)+16*i
                if p.u16(r+6)!=0x101 or p.text(p.u32(r+8))!="PpScreenSizeParam":continue
                reg=p.u16(r); pp=fp+p.u32(fp+24+4*reg)
                named += [p.u16(pp+2+2*k)*16 for k in range(p.u16(pp))]
            assert named==[48]
            c = struct.unpack(">4f",struct.pack(">4I",*words(48)))
            assert c == tuple(struct.unpack(">f",struct.pack(">f",x))[0] for x in
                              (1/1280,1/720,-1/1280,-1/720))
            if name == "distortion":
                assert info(64) == (0x17,0,0b0111)
                coords=src(words(64)[1]);assert coords[0]==0 and coords[1:3]==dst(mad[0]) and coords[3][:2]==(0,1) and not coords[4]
                assert p.u32(fp) == 0x50 and words(64)[0]&1
            selected[name] = fpidx,c
    if len(selected)!=2:
        raise ValueError("expected retail distortion and fused distortion program")
    for k,(n,c) in selected.items():
        print(f"{k}: FP{n}, T6.xy displacement; PpScreenSizeParam patch +0x30; authored 720p default {c}")
    print("Standalone: T0.rgb at uv + displacement / (1280, 720); no RGB addition or T6 opacity.")

if __name__=="__main__":
    ap=ArgumentParser(description=__doc__);ap.add_argument("post_pak",type=Path)
    audit(ap.parse_args().post_pak)
