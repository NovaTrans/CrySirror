#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Evaluate the installed straight-line FP73's RGBA at one controlled pixel.
This complements a Metal test without using its hand-translated shading math.
It is not an emulator capture. The fixture explicitly supplies VS varyings,
global constants, texture texels and native sampled depth.
"""
import argparse, math, struct
from pathlib import Path
from audit_nd_particle_post import PAK

def evaluate(p, scene_w=2., with_fog=False):
    t,=p.items['MATERIAL_TABLE_1'];u=p.u32;h=p.u16
    m,=(u(u(t+32)+4*i) for i in range(u(t+12)) if p.text(u(u(u(t+32)+4*i)))=='general/particles/smoke-billow/default')
    d=u(u(u(m+16))+16); idx=h(d); f=u(u(t+28)+16*idx+12)
    assert idx==73 and u(f)==0x360
    names={h(k):p.text(u(k+12)) for i in range(h(d+10)) if h((k:=u(d+20)+i*16)+6)in(0x100,0x101)}
    patches={16*h(r+2+2*j):names[k] for k in range(u(f+20)) for r in [f+u(f+24+4*k)] for j in range(h(r))}
    ambient=(.4,.2,.5,0.); fog=(.2,.4,.65,0.) if with_fog else (0.,)*4
    vals={'g_vViewport':(0.,-128.,1/128.,-1/128.),'g_particleAmbient':ambient,
          'g_fogRangeInfo':(.8,.2,0.,1.) if with_fog else (0.,)*4,'g_fogHeightRangeInfo':(0.,0.,0.,.25) if with_fog else (0.,)*4,
          'g_fogColorInfo':fog,'g_fogDensityInfo':(.8,.2,0.,0.) if with_fog else (0.,1.,0.,0.),
          'g_screenViewParameter':(0.,scene_w*.5,0.,0.)}
    assert set(vals)==set(names.values())
    def srgb(v):return ((v/255+.055)/1.055)**2.4
    # D24 synthetic value 0x800000, most-significant byte appears in sample.w.
    tex={11:(0.,0.,0.,128/255),1:(srgb(128),srgb(64),1.,0.),0:(1.,128/255,0.,0.)}
    inputs={0:(64.5,64.5,.25,1.),1:(0.,.0999755859375,.5,0.),4:(.5,.5,0.,1.),
            5:(139.5*.5,139.5,139.5*.25,.470703125),6:(0.,0.,0.,1.),8:(0.,)*4}
    rs=[[[0.]*4 for i in range(64)] for j in range(2)]
    cc=[0.]*4
    def half(v):return struct.unpack('>e',struct.pack('>e',v))[0]
    def single(v):return struct.unpack('>f',struct.pack('>f',v))[0]
    def wr(i):v=u(i);return(v<<16&0xffffffff)|(v>>16)
    def vec(op,*args):return [op(*v) for v in zip(*args)]
    pc=0;n=0
    while pc<u(f):
        at=pc;dst,*reg=[wr(f+u(f+16)+pc+4*k)for k in range(4)]; pc+=16
        c=None
        if any(v&3==2 for v in reg):
            c=vals[patches[pc]] if pc in patches else [struct.unpack('>f',wr(f+u(f+16)+pc+4*k).to_bytes(4,'big'))[0]for k in range(4)]
            pc+=16
        def src(k):
            w=reg[k];typ=w&3
            q=rs[w>>8&1][w>>2&63] if typ==0 else inputs[dst>>13&15] if typ==1 else c
            assert q is not None
            z=[q[w>>(9+2*j)&3]for j in range(4)]
            if (k==0 and w>>29&1)or(k!=0 and w>>18&1):z=list(map(abs,z))
            return [-x for x in z] if w>>17&1 else z
        op=(dst>>24)&63;a=src(0)
        if op==1:out=a
        elif op==2:out=vec(lambda x,y:x*y,a,src(1))
        elif op==3:out=vec(lambda x,y:x+y,a,src(1))
        elif op==4:out=vec(lambda x,y,z:x*y+z,a,src(1),src(2))
        elif op==5:out=[sum(x*y for x,y in zip(a[:3],src(1)[:3]))]*4
        elif op==8:out=vec(min,a,src(1))
        elif op==9:out=vec(max,a,src(1))
        elif op==0x11:out=list(map(math.floor,a))
        elif op==0x17:out=tex[dst>>17&15]
        elif op==0x1c:out=[2**a[0]]*4
        elif op==0x3a:out=[v/src(1)[0]for v in a]
        else:raise ValueError(f'unexpected {at:x} {op:x}')
        assert reg[1]>>28&7==0
        if dst>>31:out=[min(1.,max(0.,v))for v in out]
        out=list(map(half if dst>>7&1 or (dst>>22&3)==1 else single,out))
        for j in range(4):
            if not dst>>(9+j)&1:continue
            pred=reg[0]>>18&7;select=cc[reg[0]>>(21+2*j)&3]
            assert pred in(5,7)
            if pred==5 and not select:continue
            rs[dst>>7&1][dst>>1&63][j]=out[j]
            if dst>>8&1:cc[j]=out[j]
        n+=1
        if dst&1:break
    assert pc==u(f)
    rgb_a=rs[1][0]
    return n,rgb_a,[half(rgb_a[k]*rgb_a[3])if k<3 else rgb_a[3] for k in range(4)]

if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__);ap.add_argument('particle_pak',type=Path);args=ap.parse_args();p=PAK(args.particle_pak)
    for w,fog in ((2.,False),(1.25,False),(2.,True)):
        n,a,f=evaluate(p,w,fog); print(f'{n} native FP instructions; {w=} {fog=}; source RGBA={a}, clear-target blended field={f}')
