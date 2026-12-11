#!/usr/bin/env python3
"""Interpret shipped regular/noise post-fog FP142, with the output of the original
PPU settings-bank replay and controlled depth/noise/view-ray samples. This tests
the two paths and premultiplied channels, not their activation on one game frame."""
import argparse,struct,math,json
from pathlib import Path
from audit_nd_particle_post import PAK
def evaluate(p,bank,depth,noise=1.,ray_y=0.,physical=False):
    t,=p.items['MATERIAL_TABLE_1'];u=p.u32;h=p.u16
    m,=(u(u(t+32)+4*i) for i in range(u(t+12)) if p.text(u(u(u(t+32)+4*i)))=='levels/post/f16-resolve-fog/Default')
    d=u(u(u(m+16)+14*4)+16);idx=h(d);f=u(u(t+28)+16*idx+12)
    assert idx==142 and u(f)==0x5a0
    names={h(k):p.text(u(k+12))for i in range(h(d+10)) if h((k:=u(d+20)+i*16)+6)in(0x100,0x101)}
    patches={16*h(r+2+2*j):names[k] for k in range(u(f+20)) for r in [f+u(f+24+4*k)] for j in range(h(r))}
    valkeys={'g_fogAmbientColorInfo':512,'g_fogRangeInfo':528,'g_fogHeightRangeInfo':544,'g_fogColorInfo':576,'g_fogDensityInfo':592,'g_skyFogColorInfo':640,'g_skyFogRangeInfo':656,'g_skyFogDensityInfo':672}
    vals={k:bank[hex(o)]for k,o in valkeys.items()}
    vals['g_screenViewParameter']=bank['0x110'];vals['g_viewWorldParameters[1]']=bank['0x130']
    assert set(vals)==set(names.values()),(names,vals)
    word=round(depth*((1<<24)-1));tex={4:(noise,0.,0.,0.),0:((word>>8&255)/255.,(word&255)/255.,0.,(word>>16)/255.)}
    inputs={4:(.5,.5,0.,ray_y)}
    from nd_fragment_probe import execute
    branch,result=execute(p,f,patches,vals,tex,inputs,physical)
    assert branch in ("geometry","far")
    return branch,result
if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__);ap.add_argument('post_pak',type=Path);ap.add_argument('ppu_output',type=Path);a=ap.parse_args();p=PAK(a.post_pak)
    for row in a.ppu_output.read_text().splitlines():
        title,js=row.split('{',1);b=json.loads('{'+js);print(title.strip())
        for z,y,n in [(0.995,0.,1.),(.998,0.,1.),(.9981,0.,1.),(1.,0.,1.),(1.,.3,1.),(1.,-.3,1.),(1.,0.,.5)]:
            name,result=evaluate(p,b,z,n,y)
            assert (name,result)==evaluate(p,b,z,n,y,True),(title,z,result,evaluate(p,b,z,n,y,True))
            assert (name=="geometry")==(z<0.998046875)
            print(f'  z={z:.4f} rayY={y: .1f} T4={n} -> {name}: {result}')
