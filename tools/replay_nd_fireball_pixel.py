#!/usr/bin/env python3
"""Follow original tanker FP70 on isolated shader inputs. RGBA reads from the
three samplers are separate controlled texels, not the console's live frame."""
import argparse,struct,json
from pathlib import Path
from audit_nd_particle_post import PAK
from nd_fragment_probe import execute

def run(p,bank):
    t,=p.items['MATERIAL_TABLE_1'];u=p.u32;h=p.u16
    m,=(u(u(t+32)+4*i)for i in range(u(t+12)) if p.text(u(u(u(t+32)+4*i)))=='general/particles/explosion-02-fog/default')
    d=u(u(u(m+16))+16);idx=h(d);f=u(u(t+28)+16*idx+12)
    assert idx==70 and u(f)==0x3f0
    names={h(k):p.text(u(k+12))for i in range(h(d+10)) if h((k:=u(d+20)+i*16)+6)in(0x100,0x101,0x102)}
    patches={16*h(r+2+2*j):names[k] for k in range(u(f+20)) for r in [f+u(f+24+4*k)]for j in range(h(r))}
    vals={n:bank[k]for n,k in [('g_fogRangeInfo','range'),('g_fogHeightRangeInfo','height'),('g_fogColorInfo','color'),('g_fogDensityInfo','density')]}
    # Bind all six actual FP material scalar slots from this material's
    # property block, with neither a guessed 1.0 nor an inferred sampler mask.
    for i in range(h(d+10)):
        k=u(d+20)+i*16
        if h(k+6)==0x102:
            row=struct.unpack_from('>4f',p.b,u(d+28)+u(k+8))
            vals[names[h(k)]]=row
    assert set(vals)==set(names.values()),vals
    assert abs(vals['g_fDistScale'][0]-.2)<1.e-5 and vals['g_fAlphaIntensity'][0]==3.,vals
    for height,params,coverage,greens in [(0.,(1.,2.,.5,1.5),.15,(.8,.4,.9)),(-150.,(1.,2.,.5,1.5),.15,(.8,.4,.9)),(0.,(1.,2.,.5,1.5),.95,(.8,.4,.9)),(0.,(1.,2.,.5,1.5),.15,(.25,.4,.9))]:
        # Native VP output -> fragment varyings: in4 world xyz and clip W,
        # in5 final vertex tint and threshold, in6 authored per-corner UV,
        # in11 four independently generated particle shader parameters.
        inputs={4:(3.,height,4.,20.),5:(10.0,3.,1.,coverage),6:(.5,.5,0.,0.),11:params}
        points={}
        def sample(i):
            def take(a,b):
                points[i]=(a[0],a[1]);assert b[0]==0.
                return (.91,greens[i],.81,.73)
            return take
        _,out=execute(p,f,patches,vals,{i:sample(i)for i in range(3)},inputs)
        _,control=execute(p,f,patches,vals,{i:sample(i)for i in range(3)},inputs,False)
        assert out==control and out[3]==0. and set(points)=={0,1,2}
        print(f'{height=} {coverage=} masks={greens}; texture UV={points}; FP70 RGBA={out}')
if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__);a.add_argument('particle',type=Path);a.add_argument('banks',type=Path);o=a.parse_args()
    bank=json.loads(o.banks.read_text());assert bank['group']==2 and bank['record']=='0xf8cd5e96';run(PAK(o.particle),bank)
