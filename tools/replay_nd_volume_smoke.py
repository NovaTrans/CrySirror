#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Evaluate the installed tanker FP151 on independent source texels and constant-bank controls.
Compares only the material source, before UNORM/display/PS3 presentation. No art is embedded.
"""
import argparse,json,struct,hashlib
from pathlib import Path
from audit_nd_particle_post import PAK
from nd_fragment_probe import execute

def original_varyings(p,vp,inputs,constants):
    # The installed program has only MOV,MUL,MAD,DPH and no paired scalar
    # instruction. Fail rather than extrapolate these four ops to unknown VPs.
    u,h=p.u32,p.u16; pc=vp+u(vp+16); code=p.b[pc:pc+16*h(vp)]
    assert hashlib.sha256(code).hexdigest()=='b52a405593eb8158a073de6d2a8e0911ff84aa2db2b6e26da1c003d403f8f8ed'
    tmp=[[0.]*4 for i in range(64)];out=[[0.]*4 for i in range(32)]
    for a,b,c,d in struct.iter_unpack('>4I',code):
        assert b>>27==0
        op=(b>>22)&31
        def get(q):
            typ=q&3
            x=(tmp[(q>>2)&63] if typ==1 else inputs[(b>>8)&15] if typ==2 else constants[(b>>12)&1023] if typ==3 else None)
            assert x is not None
            return [(-1 if q>>16 else 1)*x[(q>>k)&3]for k in (14,12,10,8)]
        x=get(((b&255)<<9)|(c>>23))
        if op in (2,6,4):y=get((c>>6)&0x1ffff)
        if op==4:z=get(((c&63)<<11)|(d>>21))
        values= x if op==1 else [x[j]*y[j] for j in range(4)] if op==2 else [x[j]*y[j]+z[j] for j in range(4)] if op==4 else [sum(x[j]*y[j] for j in range(3))+y[3]]*4 if op==6 else None
        assert values is not None,op
        dest=out[(d>>2)&31] if (a>>30)&1 else tmp[(a>>15)&63]
        for i in range(4):
            if (d>>(16-i))&1:dest[i]=values[i]
    return out

def smoke(p,area):
    t,=p.items['MATERIAL_TABLE_1'];u=p.u32;h=p.u16
    m,=(m for i in range(u(t+12)) if p.text(u(m:=u(u(t+32)+4*i)))=='general/particles/smoke-lit2-fog/default')
    rows=[u(u(u(m+16)+4*j)+16)for j in range(u(m+12))]
    assert [h(z)for z in rows]==[151]*5
    d=rows[0];f=u(u(t+28)+16*h(d)+12);assert u(f)==0x7f0
    names={};vals={};slots={}
    for i in range(h(d+10)):
        a=u(d+20)+i*16;cl=h(a+6);k=h(a)
        if cl in(0x100,0x101,0x102):
            names[k]=p.text(u(a+12))
            if cl==0x102:vals[names[k]]=struct.unpack_from('>4f',p.b,u(d+28)+u(a+8))
        if cl==0x202:slots[k]=u(a+12)
    assert slots=={1:1,5:2,6:3,7:3,2:4,3:5,4:6,0:7}
    patches={16*h(r+2+2*j):names[i]for i in range(u(f+20))for r in [f+u(f+24+i*4)]for j in range(h(r))}
    assert patches[0x6e0]=='g_particleAmbient' and patches[0x620]==patches[0x670]=='g_coolingMaskMul'
    vals.update({n:area[k]for n,k in [('g_fogRangeInfo','range'),('g_fogHeightRangeInfo','height'),('g_fogColorInfo','color'),('g_fogDensityInfo','density')]})
    vals.update(g_vCameraPosition=(0.,0.,0.,1.),g_vViewport=(0.,-128.,1/128.,-1/128.),
                g_screenViewParameter=(0.,16.,0.,0.),g_particleAmbient=(.125,.13,.15,1.))
    # Trace Cull → VP slots even in the presence of different mask scrolls.
    # The camera projection is deliberately identity, not a PS3 camera capture.
    c={16+i:[float(i==j)for j in range(4)]for i in range(4)}
    for k in range(h(d+10)):
        a=u(d+20)+16*k;src=h(a)
        if h(a+6)==2:c[src]=struct.unpack_from('>4f',p.b,u(d+28)+u(a+8))
    c[467]=(.2,.4,.6,0.);particle_uv=(.33,.82,0.,0.)
    vpin={0:(10.,15.,-20.,1.),1:particle_uv,2:(0.,0.,-1.,1.),3:(-2.,0.,0.,1.),4:(1.,2.,3.,.27),5:(2.5,.18,-.75,.6)}
    vp=u(u(t+28)+16*h(d)+8)
    vpouts=original_varyings(p,vp,vpin,c)
    assert vpouts[11][:3]==list(vpin[2][:3]) and vpouts[12]==list(vpin[3]) and vpouts[14]==list(vpin[5])
    near=lambda a,b:all(abs(x-y)<.0002 for x,y in zip(a,b))
    assert near(vpouts[7][:3],vpin[0][:3]) and near(vpouts[8],(.2,.8,1.8,.27))
    for slot,pair in [(9,((466,465,464,463),(450,449,448,447))),(10,((462,461,460,459),(458,457,456,455))),(13,((454,453,452,451),None))]:
        xy=[]
        for rule in pair:
            xy+=list(particle_uv[:2]) if rule is None else [particle_uv[i]*c[rule[i]][0]+vpin[5][0]*c[rule[2+i]][0] for i in range(2)]
        assert near(vpouts[slot],xy),(vpouts[slot],xy)
    print('57 retail VP instructions: V2 normal/V3 full tangent/V4 tint and alpha/V5, five distinct native UVs pass')
    # Varyings are post-VP; basis V8,V9 nondegenerate and V4.w positive,
    # so the kernel never depends on special cases of reciprocal/normalize.
    v={0:(64.5,64.5,.25,1.),4:(3.,0.,-20.,20.),5:(5.,2.,1.,.8),6:(.3,.4,.7,.8),
       7:(.1,.2,.3,.4),8:(0.,1.,0.,0.),9:(1.,0.,0.,1.),10:(.3,.4,.7,.8),11:(0.,0.,.80,1.5)}
    tex={0:(.1,.12,.3,1.),1:(.8,.4,.2,1.),2:(.1,.1,.3,1.),3:(.2,.48,.7,.53),4:(.7,.61,.25,.42),5:(.2,.5,.6,.5),
          6:(.1,.19,.7,.4),7:(.1,.11,.7,.4),11:(0.,0.,0.,128/255)}
    inputs={'vars':v,'regs':vals,'tex':tex};output=[]
    for name,edit in [('base',{}),('raise-ambient',{'regs':{'g_particleAmbient':(.9,.7,.5,1.)}}),('heat-map-only',{'tex':{2:(.1,.03,.3,1.)}}),('near-depth-only',{'regs':{'g_screenViewParameter':(0.,10.03125,0.,0.)}}),('floor-height-only',{'vars':{4:(3.,-150.,-20.,20.)}}),('shader-z-only',{'vars':{11:(0.,0.,.1,1.5)}}),('shader-w-only',{'vars':{11:(0.,0.,.8,4.5)}})]:
        X={k:v|edit.get(k,{})for k,v in inputs.items()}
        _,out=execute(p,f,patches,X['regs'],X['tex'],X['vars']);_,check=execute(p,f,patches,X['regs'],X['tex'],X['vars'],False)
        assert out==check,(name,out,check)
        print(name,out);output.append(dict(name=name,rgba=out))
    assert output[0]['rgba']==output[5]['rgba'] # Native V5.z does not select a threshold in this variant.
    assert output[0]['rgba'][3]==output[1]['rgba'][3] and output[0]['rgba']!=output[1]['rgba']
    # FP151 records a second dependent read. T2 is not looked up at the same
    # UV as T1 (that would omit per-birth V5.z scrolling of the heat input).
    hot_coords=[];gradient=[]
    for component in (.8,.1):
        coords={}
        def sample(unit):
            def tap(a,b):
                coords[unit]=list(a[:2]);return tex[unit]
            return tap
        execute(p,f,patches,vals,{k:sample(k)for k in tex},v|{11:(0.,0.,component,1.5)})
        assert set(coords)=={0,1,2,3,4,5,6,7,11},coords
        assert abs(coords[2][0]-coords[1][0])<.001 and abs(coords[2][1]-coords[1][1]-component)<.001,(coords,component)
        # Single-variable, nonuniform T2.g: reveal the dependent V5.z
        # address without changing the source opacity or hot colour tap.
        grad={**tex,2:lambda coord,lod:(.1,.03+.1*coord[1],.3,1.)}
        _,o=execute(p,f,patches,vals,grad,v|{11:(0.,0.,component,1.5)});gradient.append(o)
        hot_coords.append(coords[1]);print(f'V5.z={component} -> hot T1.xy={coords[1]}, dependent T2.xy={coords[2]}')
    # Use half-widths actually written by the native Cull job, while holding
    # world position, all textures and C467 tint fixed. Only V3.x changes.
    parallax=[]
    for width in (1.,2.,4.,8.):
        coords={}
        def sample(unit):
            def tap(a,b):
                coords[unit]=list(a[:2]);return tex[unit]
            return tap
        edited={8:(0.,0.,-1.,1.),9:(-width*.5,0.,0.,1.)}
        execute(p,f,patches,vals,{k:sample(k)for k in tex},v|edited)
        parallax.append(coords[1][0])
        print(f'half-width {width/2}: actual FP151 T1 ({coords[1][0]:.6f},{coords[1][1]:.6f})')
    assert len(set(parallax))==4
    assert hot_coords[0]==hot_coords[1]
    assert gradient[0][:3]!=gradient[1][:3] and gradient[0][3]==gradient[1][3],gradient
    print('sampled T2 gradient at two V5.z values:',gradient)
    return output
if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__);a.add_argument('pak',type=Path);a.add_argument('bank',type=Path);a.add_argument('--emit',type=Path)
    o=a.parse_args();records=smoke(PAK(o.pak),json.loads(o.bank.read_text()))
    if o.emit:o.emit.write_text(json.dumps(records,indent=1)+'\n')
