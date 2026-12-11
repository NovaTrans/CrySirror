#!/usr/bin/env python3
"""Evaluate retail BCAS20097 particle resolve FP146 on controlled cross-depth
neighbours. No live PS3 frame or change to the display curve is implied."""
import argparse, struct
from pathlib import Path
from audit_nd_particle_post import PAK
from nd_fragment_probe import execute

UNIT=(1<<24)-1
def sample(p,full,depths,edge=.1,physical=True):
    t,=p.items['MATERIAL_TABLE_1'];u=p.u32;h=p.u16
    mat,=(u(u(t+32)+4*i) for i in range(u(t+12)) if p.text(u(u(u(t+32)+4*i)))=='levels/post/particle-techs/Default')
    d=u(u(u(mat+16))+16);idx=h(d);f=u(u(t+28)+16*idx+12)
    assert idx==146 and u(f)==0x3f0
    names={h(k):p.text(u(k+12))for i in range(h(d+10)) if h((k:=u(d+20)+i*16)+6)in(0x100,0x101)}
    patches={16*h(r+2+2*j):names[k] for k in range(u(f+20)) for r in [f+u(f+24+4*k)] for j in range(h(r))}
    vals={'g_texelSize':(1/64,1/64,1/64,1/64),'g_edgeFixingAmount':(edge,)*4}
    assert set(vals)==set(names.values())
    def enc(n):
        assert 0<=n<=UNIT
        return ((n>>8&255)/255,(n&255)/255,0.,(n>>16)/255)
    def direction(a):
        x,y=round((a[0]-.5)*64),round((a[1]-.5)*64)
        return [(-1,0),(1,0),(0,1),(0,-1)].index((x,y))
    def point(a,_):return [(direction(a)+1)/8,.25,.375,1.5]
    tex={0:(.875,.25,.375,1.5),1:enc(full),2:lambda a,b:enc(depths[direction(a)]),3:point}
    _,c=execute(p,f,patches,vals,tex,{4:(.5,.5,.5,.5)},physical)
    assert c[1:]==[.25,.375,1.],c
    return {0.125:'-X',0.25:'+X',0.375:'+Y',0.5:'-Y',0.875:'bilinear'}[c[0]]
def f32(v):return struct.unpack('f',struct.pack('f',v))[0]
def half(v):return struct.unpack('e',struct.pack('e',v))[0]
def rule(z,ns,rounded):
    # Dot constants in the original program decode UNORM24 in [0,1].
    z=f32(z/UNIT); q=half if rounded else f32
    delta=[q(abs(f32(f32(v/UNIT)-z)))for v in ns]; threshold=q(f32(.1)*(1-z))
    return 'bilinear' if max(delta)<threshold else ['-X','+X','+Y','-Y'][delta.index(min(delta))]
if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__);ap.add_argument('post',type=Path);args=ap.parse_args();p=PAK(args.post)
    # Flat surface, single-lane winner, equidistant candidates and two
    # adjacent quantisation controls at the explicitly encoded rejection boundary.
    z=round(.5*UNIT); near=round(.029*UNIT);far=round(.08*UNIT);control=round(.1*(UNIT-z))
    expected=['bilinear','-X','+X','+Y','-Y','-X','-X','-X','-X']
    i=0
    for label,ds in [('coplanar',[0]*4),('least X-',[near,far,far,far]),('least X+',[far,near,far,far]),('least Y+',[far,far,near,far]),('least Y-',[far,far,far,near]),('equal edge',[far]*4),('one code wins',[near+1,near,far,far]),
                      ('threshold-minus-one',[2,control-1,2,2]),('threshold-plus-one',[2,control+1,2,2])]:
        ns=[z+k for k in ds];out=sample(p,z,ns);independent=sample(p,z,ns,physical=False)
        assert out==independent==expected[i]==rule(z,ns,True),(label,out,independent,expected[i]);i+=1
        print(f'{label}: original={out}; port-f32={rule(z,ns,False)}; half comparison={rule(z,ns,True)}')
