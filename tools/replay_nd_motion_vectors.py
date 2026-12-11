#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Replay four retail velocity/depth fragment programs with controlled inputs.
No game bytes embedded. Outputs are shader outputs, before render state blend.
"""
import argparse
import json
import math
import struct
from pathlib import Path

from audit_nd_particle_post import PAK


def quant(x, fmt):
    return struct.unpack('>'+fmt,struct.pack('>'+fmt,x))[0]


def read_programs(p):
    t,=p.items['MATERIAL_TABLE_1'];u,h=p.u32,p.u16
    programs={}
    for m,pt in p.pointers.items():
        if p.b[pt:pt+12]!=b'levels/post/' or m+16 not in p.pointers or not 0<u(m+12)<512:
            continue
        for j in range(u(m+12)):
            ps=u(u(m+16)+4*j); d=u(ps+16); idx=h(d)
            if idx not in (148,154,155,156):continue
            f=u(u(t+28)+16*idx+12); pos=f+u(f+16)
            names={h(r):p.text(u(r+12)) for n in range(h(d+10)) if h((r:=u(d+20)+16*n)+6)==0x101}
            patches={16*h(r+2+2*j):names[k] for k in range(u(f+20)) for r in [f+u(f+24+4*k)] for j in range(h(r))}
            raw=p.b[pos:pos+u(f)]
            programs[idx]=([int.from_bytes(raw[k+2:k+4]+raw[k:k+2],'big')for k in range(0,len(raw),4)],patches)
    assert {k:4*len(v[0])for k,v in programs.items()}=={148:0x430,154:0x360,155:0x2d0,156:0x130}
    return programs


def shade(program, uv, source, params):
    code,patches=program
    regs=[[[0.]*4 for _ in range(64)] for _ in range(2)]
    cc=[0.]*4;pos=0
    while pos<len(code):
        pc=pos*4
        d,*s=code[pos:pos+4];pos+=4
        c=None
        if any(w&3==2 for w in s):
            c=params[patches[pos*4]] if pos*4 in patches else struct.unpack('>4f',struct.pack('>4I',*code[pos:pos+4]))
            pos+=4
        def src(i):
            w=s[i];tag=w&3
            if tag==0:x=regs[(w>>8)&1][(w>>2)&63]
            elif tag==1:
                assert d>>13&15==4
                x=[*uv,0.,1.]
            else:
                assert tag==2 and c is not None
                x=c
            val=[x[w>>(9+2*j)&3] for j in range(4)]
            if (i==0 and w>>29&1)or(i!=0 and w>>18&1):val=list(map(abs,val))
            return [-z for z in val] if w>>17&1 else val
        a,b=src(0),src(1); op=d>>24&63
        if op==1:res=a
        elif op==2:res=[x*y for x,y in zip(a,b)]
        elif op==3:res=[x+y for x,y in zip(a,b)]
        elif op==4:res=[x*y+z for x,y,z in zip(a,b,src(2))]
        elif op in(5,6):res=[sum(x*y for x,y in zip(a[:3 if op==5 else 4],b))]*4
        elif op==11:res=[float(x>=y)for x,y in zip(a,b)]
        elif op==13:res=[float(x>y)for x,y in zip(a,b)]
        elif op==14:res=[float(x!=y)for x,y in zip(a,b)]
        elif op==0x11:res=list(map(math.floor,a))
        elif op==0x17:
            assert (d>>17&15)==0
            res=source
        elif op==0x1b:res=[1/math.sqrt(a[0]) if a[0]>0 else math.inf]*4
        elif op==0x1c:res=[2**a[0]]*4
        elif op==0x23:res=list(map(math.sin,a))
        elif op in (0x3a,0x3b):
            den=b[0] if op==0x3a else math.sqrt(b[0])
            res=[x/den if den else math.copysign(math.inf,x) for x in a]
        else:raise ValueError(f'unknown operation 0x{op:x} at 0x{pc:x}')
        assert s[1]>>28&7==0
        if d>>31:res=[max(0.,min(1.,z))for z in res]
        for j in range(4):
            if not(d>>(9+j)&1):continue
            cond=s[0]>>18&7;comp=cc[s[0]>>(21+2*j)&3]
            if cond!=7 and not(cond&(1 if comp<0 else 2 if comp==0 else 4)): continue
            z=quant(res[j],'e' if d>>7&1 or d>>22&3==1 else 'f')
            if not d>>30&1:regs[d>>7&1][d>>1&63][j]=z
            if d>>8&1:cc[j]=z
        if d&1:break
    assert pos==len(code)
    return regs[1][0]


def main(pak, emit):
    programs=read_programs(PAK(pak));uv=(.625,.375)
    par={'g_screenViewParameter':(-1.,2.,0.,0.),'g_texelSize':(1/1280.,1/720.,1280.,720.),
         'g_motionBlurInfo':(1.,1.,0.,0.),'g_motionBlurRangeInfo':(0.,0.,1.,0.),
         'g_motionBlurVelocity':(.125,-.25,0.,0.),'g_explosionCenter':(.1,-.3,.25,1.4),
         'g_explosionFactor':(.7,.35,.8,0.),'g_multiPassParameter[0]':(2.,-2.,-1.,1.),'g_multiPassParameter[1]':(.5,-.5,0.,0.)}
    # Full world/view translations are deliberately synthetic, never a retail tanker frame.
    for i in range(4):
        identity=[float(i==j)for j in range(4)]
        if i<3:par[f'g_viewWorldParameters[{i}]']=identity
        v=[0.,0.,1.,0.] if i==3 else identity
        for k in('g_worldToScreenParameters','g_lastFrameWorldToScreenParameters'):
            par[f'{k}[{i}]']=v
    out=[]
    for idx in [148,154,155,156]:
        for mode,param in [('base',{}),('prev_camera',{ 'g_lastFrameWorldToScreenParameters[0]':(1.,0.,0.,-.125) }),
               ('no_train',{'g_motionBlurVelocity':(0.,0.,0.,0.)}),('no_radial',{'g_explosionFactor':(.7,.35,0.,0.)})]:
            for mask in (0,15,16,31,32,47,48,63,64,96,128,160,224,255):
                # Source is an encoded depth/stencil texel supplied to the shader, not a guessed camera texture.
                src=[78/255,61/255,mask/255,156/255]
                p=par|param
                rgba=shade(programs[idx],uv,src,p)
                out.append(dict(fp=idx,mode=mode,mask=mask,rgba=rgba))
    row=lambda idx,mode,mask:next(x['rgba']for x in out if (x['fp'],x['mode'],x['mask'])==(idx,mode,mask))
    for i in (148,154,155,156):
        print(i,*(f'{a}/{b} {row(i,a,b)}'for a,b in [('base',0),('base',32),('prev_camera',0),('no_train',0),('no_radial',0)]))
    assert row(154,'base',0)==[0.]*4 and row(154,'prev_camera',0)[2]!=0 and row(154,'prev_camera',0)[:2]==[0.,0.]
    assert row(155,'base',0)[2:]!=[0.,0.] and row(155,'base',32)==[0.]*4 and row(155,'no_train',0)==[0.]*4
    assert row(156,'base',16)==[quant(127/255,'e'),1.,quant(156/255,'e'),1.]
    assert row(148,'base',0)[:2]!=row(148,'no_radial',0)[:2]
    if emit:emit.write_text(json.dumps(dict(uv=uv,params=par,controls=out),indent=1)+'\n')


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('pak',type=Path);p.add_argument('--emit',type=Path)
    a=p.parse_args();main(a.pak,a.emit)
