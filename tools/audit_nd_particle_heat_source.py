#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Audit the installed chapter-one heat emitter and its normal material variants.
Inputs are local unpacked BCAS20097 particle.pak and part-trainwreck DC; no retail
bytes, synthetic inputs or guessed distortion amount are embedded. The report
describes available programs; it does not pretend to be a captured RSX frame.
"""
import argparse
from pathlib import Path
import struct
from audit_nd_particle_post import PAK, sid

def verify(part, dc):
    b=dc.read_bytes()
    name=b'fire-debris-med-tw/distortion-emitter'
    want=b'general/particles/smoke-billow/default'
    u32=lambda o: struct.unpack_from('>I',b,o)[0]
    found=[]
    start=0
    while (o:=b.find(bytes.fromhex('de5c0008'),start))!=-1:
        start=o+1
        if o+0xb0>len(b):continue
        n=u32(o+16)
        if n<len(b) and b[n:n+len(name)+1]==name+b'\x00':found.append(o)
    assert len(found)==1
    o,=found
    assert b[o+0x48]&15==6 and b[o+0x4c]==4 and u32(o+0x60)==sid(want.decode())
    headers,params=u32(o+0x58),u32(o+0x5c)
    attr={}
    for j in range(b[o+0x4d]):
        typ,num,_,first=b[headers+4*j:headers+4*j+4]
        for i in range(first,first+num):
            x,k,l,d,c=struct.unpack_from('>fBBBB',b,params+8*i)
            if d==4:assert typ==5 and k==2 and l==0;attr[c]=x
    assert attr=={0:10,1:11,2:12,3:9}
    p=PAK(part); t,=p.items['MATERIAL_TABLE_1'];u=p.u32;h=p.u16
    materials=[u(u(t+32)+4*i) for i in range(u(t+12))]
    m,=(m for m in materials if p.text(u(m))==want.decode())
    assert u(m+24)==sid(want.decode())
    names={u(d+12):p.text(d+52) for d in p.items['VRAM_DESC']}
    normals=[];debug=[];offsets={}
    for j in range(u(m+12)):
        ps=u(u(m+16)+4*j);tec=p.text(u(u(u(t+36)+4*h(ps+10))+4))
        if tec!='particle':continue
        d=u(ps+16);idx=h(d);tbl=u(d+20);st=u(d+24);fr=u(u(t+28)+16*idx+12)
        code=fr+u(fr+16)
        def w(off):return tuple(((x<<16)&0xffffffff)|(x>>16) for x in struct.unpack_from('>4I',p.b,code+off))
        regs={};textures={};glo={};constants={}
        for k in range(h(d+10)):
            r=tbl+16*k; reg=h(r); cls=h(r+6)
            if cls==0x202:
                slot=u(r+12); textures[reg]=(u(u(st+16*slot)),p.b[st+16*slot+13]&0x70)
            elif cls==0x201:glo[reg]=p.text(u(r+8))
            elif cls in (0x100,0x101,0x102):
                n=p.text(u(r+12)); pp=fr+u(fr+24+4*reg)
                regs[n]=[16*h(pp+2+2*i) for i in range(h(pp))]
            elif cls==2:constants[p.text(u(r+12))]=struct.unpack_from('>4f',p.b,u(d+28)+u(r+8))
        assert glo=={11:'CurrentDepthBufferSampler'}
        assert textures=={1:(0x109b97c8,0x70),0:(0x646b0c0e,0)}
        assert 'smokebillow-color.tga/' in names[textures[1][0]]
        assert 'big-cloud-trans.tga/' in names[textures[0][0]]
        assert constants['g_fDepthBlend']==(.5,)*4
        if 'g_fDebugOverrideAlpha' in regs:debug.append((j,idx));continue
        normals.append((j,idx)); offsets={n:sorted(v) for n,v in regs.items()}
        assert offsets=={'g_vViewport':[0x10,0x30],'g_particleAmbient':[0x180],
            'g_fogRangeInfo':[0x90],'g_fogHeightRangeInfo':[0x70], 'g_fogColorInfo':[0x1e0,0x300],
            'g_fogDensityInfo':[0x2e0],'g_screenViewParameter':[0x240,0x270]}
        assert sum(([q for q in rs] for rs in offsets.values()),[]).count(0x350)==0
        assert w(0x350)==(0,0,0,0)
        assert w(0x340)[0]==0x09000e81 # MAX H0.rgb, H0, 0 (ends program).
        assert (w(0x1b0)[0]>>17)&15==1 and (w(0x320)[0]>>17)&15==0
        assert w(0x330)[0]==0x82401080 and (w(0x330)[2]>>9)&3==1 # saturate, mask.g
        assert [h(d+k) for k in (0x30,0x32)]==[0x302,0x303]
        vp=u(u(t+28)+16*idx+8);pc=vp+u(vp+16)
        assert h(vp)==17 and u(vp+4)==0x13 # V0, V1, V4, not a generic sprite declaration.
        assert u(vp+20)==1 and u(vp+24)==464
        bank=(vp+24+4+15)&~15
        assert struct.unpack_from('>4f',p.b,bank)==(0.,0.0999755859375,0.,0.)
        op=lambda n:struct.unpack_from('>4I',p.b,pc+16*n)
        v3,v4=op(3),op(4)
        assert ((v3[1]>>22)&31,(v3[1]>>8)&15,(v3[1]>>12)&1023,(v3[3]>>2)&31)==(2,4,467,8)
        assert ((v4[1]>>22)&31,(v4[1]>>8)&15,(v4[3]>>2)&31)==(1,4,8)
        zero=op(5)
        src0=((zero[1]&255)<<9) | (zero[2]>>23)
        assert src0&3==3 and src0>>8==0  # positive c464.xxxx exclusively
        assert ((zero[1]>>22)&31,(zero[1]>>12)&1023,(zero[3]>>2)&31)==(1,464,11)
    assert normals==[(0,73),(2,73),(6,73),(8,73)] and debug==[(4,75)]
    print('Original emitter: group 6, material 988bd09f, V4.rgba map = [10,11,12,9].')
    print('Ordinary FP73 rows:',normals,'debug-only parameter set:',debug)
    print('T1: smokebillow-color (RGB conversion); T0: big-cloud-trans (linear, green opacity); T11: current depth.')
    print('VP multiplies V4.rgb by C467; passes V4.a. FP clamps outgoing RGB >=0 after fog, SRC_ALPHA blend.')
    print('Patched constant locations (bytes):', {k:[hex(x) for x in v] for k,v in offsets.items()})
    print('Asset probe only; see companion SPU colour replay for half4 packing. No frame or per-pixel displacement inferred.')
if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__);a.add_argument('particle_pak',type=Path);a.add_argument('part_trainwreck',type=Path);ns=a.parse_args()
    verify(ns.particle_pak,ns.part_trainwreck)
