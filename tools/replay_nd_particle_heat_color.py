#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Run the original BCAS20097 SPU type-1 shader, type-2 position, type-3 UV and type-5 colour mappers on a bounded
local-store fixture. No DMA/I/O, no retail code embedded. This is a single
native subroutine test; root flags and colour are fixture inputs, not a capture.
"""
import argparse, hashlib, math, operator, re, shutil, struct, subprocess
from pathlib import Path

def replay(job, dc, attrs, root_tint=(1,1,1,1), inherit=False, kind=5, emitter="fire-debris-med-tw/distortion-emitter", debug=False,life_phase=.5):
    assert hashlib.sha256(job).hexdigest()=='af18336bc2473cd27e1c7a991c2f7447d9a1f701a5b19b713ec35b6541e2cd7c'
    d={"fire-debris-med-tw/distortion-emitter":0xbf30,"igc-train-wreck-tankerexplode-a/fireballOut-emitter":0x7370,"igc-train-wreck-tankerexplode-a/smokeOut-emitter":0x57d0,"igc-train-wreck-tankerexplode-a/fireballUp-emitter":0xbd0}[emitter]
    rd=lambda off:struct.unpack_from('>I',dc,off)[0]
    assert dc[rd(d+16):].split(b'\0',1)[0]==emitter.encode()
    p=rd(d+0x58)
    maps=[tuple(dc[i:i+4]) for i in range(p,p+4*dc[d+0x4d],4)]
    typ,cnt,_,first=next(x for x in maps if x[0]==kind)
    # Native dispatch table 0xf374 + 4*(type-1), plus its actual brsl target.
    base=0x4000; target=struct.unpack_from('>I',job,0xf374+4*(typ-1))[0]-base
    calls={5:(0xf708,'336c2280'),3:(0xf668,'33690980'),2:(0xf618,'3370b080'),1:(0xf5c8,'336e4880')}
    assert (target,job[target+0x3c:target+0x40].hex())==calls[kind]
    prog=DIS; mem=bytearray(0x40000); mem[base:base+len(job)]=job
    ctx,pr,desc,particle,root,geom,globalp,params,out=range(0x21000,0x2a000,0x1000)
    # Original 0x761208 layout; the density VP also consumes V5.
    lit=emitter=="igc-train-wreck-tankerexplode-a/smokeOut-emitter"
    stride=48 if lit else 32 if emitter!="fire-debris-med-tw/distortion-emitter" else 24
    off=({1:40,2:0,3:12,5:30}if lit else{1:24,2:0,3:12,5:16})[kind]
    def put(a,x):struct.pack_into('>I',mem,a,x)
    mem[desc:desc+0x110]=dc[d:d+0x110]
    count=struct.unpack_from('>H',dc,d+0x4e)[0]
    mem[params:params+8*count]=dc[rd(d+0x5c):rd(d+0x5c)+8*count]
    for a,x in [(ctx+16,globalp),(ctx+20,desc),(ctx+36,geom),(globalp+320,root),
                (pr,desc),(pr+8,particle),(pr+20,1),(pr+24,4),(desc+92,params),(geom+44,stride)]:put(a,x)
    if kind in (1,2):
        # Inactive RSX vertex inputs have register/offset sentinels. A zero
        # offset on absent streams aliases V0 and destroys a valid position.
        for j in range(16):mem[geom+48+4*j:geom+52+4*j]=bytes([255])*4
        attrs_layout=([(0,3,2,0),(1,2,3,12),(2,3,3,16),(3,4,3,22),(4,4,3,30),(5,4,3,40)]if lit else[(0,3,2,0),(1,2,3,12),(4,4,3,16),(5,4,3,24)])
        for j,num,fmt,ofs in attrs_layout:mem[geom+48+4*j:geom+52+4*j]=bytes([num,fmt,j,ofs])
        # The kind-0 facing branch uses job+32 for the camera/inverse-view basis.
        camera=0x2a000;put(ctx+32,camera)
        for i in range(4):
            struct.pack_into('>4f',mem,camera+96+16*i,*[float(i==j)for j in range(4)])
        struct.pack_into('>4f',mem,root+112,0.,0.,0.,1.)
    if kind==1:
        heads,keys=0x2b000,0x2c000;size=struct.unpack_from('>H',dc,d+40)[0]
        rawh=dc[rd(d+56):rd(d+56)+4*size];mem[heads:heads+len(rawh)]=rawh
        n=max((struct.unpack_from('>H',rawh,4*j+2)[0]&8191)+rawh[4*j+1]for j in range(size))
        mem[keys:keys+16*n]=dc[rd(d+60):rd(d+60)+16*n];put(desc+56,heads);put(desc+60,keys)
        struct.pack_into('>f',mem,pr+16,life_phase)
    mem[geom+{1:71,2:51,3:55,5:67}[kind]]=off
    struct.pack_into('>H',mem,root,4 if inherit else 0)
    struct.pack_into('>f',mem,root+32,root_tint[3])
    struct.pack_into('>4f',mem,root+64,*root_tint)
    for i,v in attrs.items():struct.pack_into('>f',mem,particle+16+4*i,v)
    mem[out:out+4*stride]=bytes([0x55])*(4*stride)
    r=[bytes(16) for _ in range(128)]
    num=lambda b:int.from_bytes(b,'big')
    def packed(n,width=4):return (n%(1<<(8*width))).to_bytes(width,'big')
    def splat(n,width=4):return packed(n,width)*(16//width)
    def word(n):return num(r[n][:4])
    def lanes(width,f,*regs,signed=False):
        return b''.join(packed(f(*(int.from_bytes(r[j][i:i+width],'big',signed=signed) for j in regs)),width) for i in range(0,16,width))
    def rot(b,n):n%=16;return b[n:]+b[:n]
    def ft(v):return struct.unpack('>f',packed(v))[0]
    def fb(v):return num(struct.pack('>f',v))
    r[0]=splat(0x3fff0);r[1]=splat(0x3c000)
    for i,v in enumerate((ctx,pr,particle,out,first,cnt),3):r[i]=splat(v)
    lo,hi={5:(0x5858,0x6e40),3:(0x3ef0,0x4140),2:(0x7bd8,0xa850),1:(0x6848,0x6e40)}[kind]
    pc=lo; trace=set()
    for steps in range(2500):
        if pc==0x3fff0-base:break
        assert lo<=pc<=hi or kind==1 and 0x438<=pc<0x7c8 or kind==2 and (0x4710<=pc<0x5810 or 0x3948<=pc<0x3ed0 or 0x14be8<=pc<=0x14bec),hex(pc)
        cur=pc;m,args=prog[pc]; trace.add(pc);pc+=4
        vs=[int(x.replace('$',''),0) for x in re.findall(r'\$\d+|-?0x[0-9a-f]+|-?\d+',args)];dst,*t=vs or [0]
        if m in ('hbrr','hbr','hbrp','nop','lnop'):continue
        if m in ('br','bi','brz','brnz','brhz','brhnz'):
            if m=='br':pc=dst
            elif m=='bi':pc=word(dst)-base
            else:
                v=word(dst)&(0xffff if 'h' in m else 0xffffffff)
                if bool(v)==('nz' in m):pc=t[0]
            continue
        if m=='lqr':r[dst]=bytes(mem[base+(t[0]&~15):base+(t[0]&~15)+16]);continue
        if m=='brsl':
            r[dst]=splat(pc+base);pc=t[0];continue
        if m in ('lqd','stqd','lqx','stqx'):
            addr=(word(t[1])+t[0])if m.endswith('d')else(word(t[0])+word(t[1]))
            addr &=0x3fff0
            if m[0]=='l':
                r[dst]=bytes(mem[addr:addr+16])
                if debug and not (base<=addr<base+len(job) or params<=addr<params+128 or 0x3b000<=addr<0x3c020):print(f'load {cur:x} {addr:x} {r[dst].hex()}')

            else:
                assert out<=addr<out+4*stride or 0x3b000<=addr<0x3c020, hex(addr)
                if debug and out<=addr<out+4*stride:print(f"store {cur:x} {addr:x} {r[dst].hex()}")
                mem[addr:addr+16]=r[dst]
            continue
        if m in ('il','ila','ilhu','iohl'):z=(splat(t[0]) if m in ('il','ila')else splat(t[0]<<16)if m=='ilhu' else lanes(4,lambda a:a|t[0],dst))
        elif m=='andbi':z=bytes(b&t[1]&255 for b in r[t[0]])
        elif m=='fsmbi':z=bytes(255 if t[0]&(1<<(15-i)) else 0 for i in range(16))
        elif m=='fsm':z=b''.join(splat(-int(bool(word(t[0])&1<<(3-i))))[:4]for i in range(4))
        elif m in ('rotqby','rotqbyi','shlqbyi'):
            n=word(t[1]) if m=='rotqby'else t[1]
            z=(r[t[0]]+bytes(32))[n&31:(n&31)+16]if m=='shlqbyi'else rot(r[t[0]],n)
        elif m in ('cwd','chd','chx','cwx'):
            w=4 if m in ('cwd','cwx')else 2
            a=(word(t[0])+word(t[1]) if m in ('chx','cwx')else word(t[1])+t[0])&(16-w)
            z=bytearray(range(16,32));z[a:a+w]=range(4-w,4);z=bytes(z)
        elif m=='shufb':
            a,b,c=(r[j]for j in t);z=bytes((a+b)[v&31] if v<128 else 0 if v<192 else 255 if v<224 else 128 for v in c)
        elif m=='selb':z=bytes((a&~c)|(b&c)for a,b,c in zip(*(r[j]for j in t)))
        elif m in ('fa','fs','fceq','fcgt','fcmgt','fi','frsqest','frest','fma','fnms','fms'):
            # The auxiliary geometry fixture uses a mathematical reciprocal estimate
            # with FI as identity, not a bitwise Cell estimate table. Report this
            # restriction separately; colour and UV do not execute these opcodes.
            f={'fi':lambda x,y:y,'fa':lambda x,y:fb(ft(x)+ft(y)), 'fs':lambda x,y:fb(ft(x)-ft(y)),'fceq':lambda x,y:-int(ft(x)==ft(y)),'fcgt':lambda x,y:-int(ft(x)>ft(y)),'fcmgt':lambda x,y:-int(abs(ft(x))>abs(ft(y))),
               'frsqest':lambda x:fb(1/math.sqrt(abs(ft(x)))) if ft(x)!=0 else 0x7f7fffff,'frest':lambda x:fb(1/ft(x)),
               'fma':lambda x,y,z:fb(ft(x)*ft(y)+ft(z)),'fnms':lambda x,y,z:fb(ft(z)-ft(x)*ft(y)),'fms':lambda x,y,z:fb(ft(x)*ft(y)-ft(z))}[m]
            z=lanes(4,f,*t)
        elif m in ('a','and','or','fm','clgt','ceqh','xor','sf','andc','nor','ceq'):
            f={'a':operator.add,'and':operator.and_,'or':operator.or_,'fm':lambda a,b:fb(ft(a)*ft(b)),'clgt':lambda a,b:-int(a>b),'ceqh':lambda a,b:-int(a==b),'ceq':lambda a,b:-int(a==b),'xor':operator.xor,'nor':lambda a,b:~(a|b),'andc':lambda a,b:a&~b,'sf':lambda a,b:b-a}[m]
            z=lanes(2 if m=='ceqh'else 4,f,*t)
        elif m in ('cgti','clgti','ceqi','ceqhi','ceqbi','cfltu','cflts','csflt','ai','andi','ori','shli','rotmi','rothmi','roti','sfi'):
            imm=t[1];w=2 if m in ('ceqhi','rothmi')else 1 if m=='ceqbi'else 4
            f={'cgti':lambda a:-int((a if a<0x80000000 else a-(1<<32))>imm),'clgti':lambda a:-int(a>(imm&0xffffffff)),'ceqi':lambda a:-int(a==imm%(1<<(8*w))),
               'ceqhi':lambda a:-int(a==imm%65536),'ceqbi':lambda a:-int(a==imm%256),'cfltu':lambda a:int(max(0,ft(a)*2**imm)), 'cflts':lambda a:int(ft(a)*2**imm),'csflt':lambda a:fb((a if a<0x80000000 else a-(1<<32))*2**(-imm)),
               'ai':lambda a:a+imm,'andi':lambda a:a&imm,'ori':lambda a:a|imm,'shli':lambda a:a<<(imm&63),
               'rotmi':lambda a:a>>(-imm&63),'rothmi':lambda a:a>>(-imm&31),'roti':lambda a:(a<<imm)|(a>>(32-imm)),'sfi':lambda a:imm-a}[m]
            z=lanes(w,f,t[0])
        elif m in ('xsbh','xshw'):
            w=2 if m=='xsbh'else 4;z=b''.join(packed(int.from_bytes(r[t[0]][i+w//2:i+w],'big',signed=True),w)for i in range(0,16,w))
        else:raise ValueError(f'unhandled original instruction {cur:x} {m} {args}')
        r[dst]=z
    else:raise ValueError('instruction budget')
    if kind==1:
        rows=[struct.unpack_from('>4e',mem,out+i*stride+off)for i in range(4)]
        assert len(set(rows))==1 and {0x6848,0x6988,0x6a24,0x438}.issubset(trace)
        return steps,rows[0]
    if kind==2:
        rows=[struct.unpack_from('>3f',mem,out+i*stride+off)for i in range(4)]
        if lit:
            return steps,rows,[(struct.unpack_from('>3e',mem,out+i*stride+16),struct.unpack_from('>4e',mem,out+i*stride+22))for i in range(4)]
        assert {0x7bd8,0x7d88,0x4710,0x4940,0x949c}.issubset(trace)
        return steps,rows
    if kind==3:
        assert {0x3ef0,0x3f44,0x40a0,0x413c,0x4140}.issubset(trace)
        assert all(mem[out+i*stride:out+i*stride+off]==bytes([0x55])*off and mem[out+i*stride+off+4:out+(i+1)*stride]==bytes([0x55])*(stride-off-4) for i in range(4))
        coords=[struct.unpack_from('>2e',mem,out+i*stride+off) for i in range(4)]
        return steps,coords
    assert {0x64f8,0x6598,0x6068,0x610c,0x6388}.issubset(trace)
    output=[bytes(mem[out+i*stride+off:out+i*stride+off+8])for i in range(4)]
    assert len(set(output))==1 and all(mem[out+i*stride:out+i*stride+off]==bytes([0x55])*off for i in range(4))
    return steps,output[0],struct.unpack('>4e',output[0])

if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__);a.add_argument('cull_job',type=Path);a.add_argument('part_trainwreck',type=Path);a.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump');o=a.parse_args()
    b=o.cull_job.read_bytes();dc=o.part_trainwreck.read_bytes()
    s=subprocess.check_output([o.objdump,'-D','-b','binary','-m','spu','-EB','--start-address=0x438','--stop-address=0x14bf0',str(o.cull_job)],text=True)
    DIS={int(k,16):(m,args.split('#')[0])for k,m,args in re.findall(r'^\s*([0-9a-f]+):\s+(?:[a-f0-9]{2} ){3}[a-f0-9]{2}\s+(\w+)[ \t]*([^\n]*)',s,re.M)}
    n,coords=replay(b,dc,{},kind=3);print(f'{n} original SPU instructions; V1 FP16 texcoords: {coords}');assert coords==[(0.,1.),(0.,0.),(1.,0.),(1.,1.)]
    # Values from installed VM, seed=1, age=.5; second input is a labelled
    # scalar control that identifies channels, not a second in-game seed.
    for attrs,t,inherit in [({10:139.59999,11:139.59999,12:139.59999,9:.4707068},(1,1,1,1),False),
                           ({10:2,11:3,12:5,9:.75},(.5,1,.25,.5),True)]:
        n,h,v=replay(b,dc,attrs,t,inherit)
        print(f'{n} instructions, 4 identical V4 vertices; root colour {inherit=}; {h.hex()} {v}')
        if inherit:assert v==(1,3,1.25,.375),v
        else:assert v==(139.5,139.5,139.5,.470703125),v

    # Test the installed density-emitter writers separately, not the distortion
    # balloon. +96 inverse-view, quaternion and roots are identity fixtures.
    # Reciprocal estimate + FI is mathematical, not a bit-exact Cell table;
    # it is followed by the retail refinement. This is not a console pose.
    for emitter in ['igc-train-wreck-tankerexplode-a/fireballOut-emitter','igc-train-wreck-tankerexplode-a/fireballUp-emitter']:
        for x,y,z,w,h in [(10.,15.,-20.,4.,2.),(-2.,7.,-3.,2.,6.)]:
            n,xyz=replay(b,dc,{0:x,1:y,2:z,17:w,18:h,19:0.},kind=2,emitter=emitter)
            expected=[(x+w/2,y+h/2,z),(x+w/2,y-h/2,z),(x-w/2,y-h/2,z),(x-w/2,y+h/2,z)]
            assert all(max(abs(a-b)for a,b in zip(row,ref))<1e-5 for row,ref in zip(xyz,expected)),(xyz,expected)
            uv=replay(b,dc,{},kind=3,emitter=emitter)[1]
            assert uv==coords
            print(emitter,n,'type-2 original instructions, V0 full extents',xyz,'type-3 V1',uv)
        n,_,color=replay(b,dc,{13:.25,14:10.,15:3.,16:1.},kind=5,emitter=emitter)
        assert color==(10.,3.,1.,.25)
        print(emitter,n,'type-5 original instructions, V4 half:',color)
        # The real effect VM with seed 2 at birth returns negative inputs.
        # Independent single-attribute controls distinguish signed fractional
        # coordinates and the original uncovered-interval fallback.
        outside=emitter.endswith('Out-emitter')
        for a,b12,ref in [(.25,.75,(.5,.84423828125 if outside else 1.90234375,.5,1.5625)),
                        (1.25,.75,(.5,.84423828125 if outside else 1.90234375,.5,1.5625)),
                        (.25,-.25,(0.,.9228515625 if outside else 2.19921875,.5,1.5625)),
                        ((-.31119278 if outside else -.29506186),(-.8111928 if outside else -.79506195),
                         (0.,.9228515625 if outside else 2.19921875,0.,1.))]:
            n,q=replay(b,dc,{11:a,12:b12},kind=1,emitter=emitter)
            assert q==ref,(q,ref)
            print(emitter,n,'type-1 original instructions: V5 from attributes',a,b12,'=',q)

    # Actual lit-smoke declaration in 761208: V2 half3 at 16, V3 half4 at 22,
    # V4 at 30 and V5 at 40 in 48 bytes. Test the type-2 mapper on that
    # declaration, not the fireball's shorter (V2,V3 inactive) declaration.
    emitter="igc-train-wreck-tankerexplode-a/smokeOut-emitter"
    for w,h,angle,tangent in ((4.,2.,0.,(-2.,0.,0.,1.)),(2.,6.,0.,(-1.,0.,0.,1.)),(1.,1.,0.,(-.5,0.,0.,1.)),(8.,2.,0.,(-4.,0.,0.,1.)),(2.,4.,90.,(0.,1.,0.,1.))):
        n,xyz,basis=replay(b,dc,{0:10.,1:15.,2:-20.,17:w,18:h,19:angle},kind=2,emitter=emitter)
        assert all(v==((0.,0.,-1.),tangent) for v in basis)
        uv=replay(b,dc,{},kind=3,emitter=emitter)[1]
        assert uv==coords
        assert all(abs(tangent[j]-.5*(xyz[3][j]-xyz[0][j]))<1e-5 for j in range(3))
        print('FP151 Cull',n,'real instructions/quad, extent/angle',w,h,angle,'V2/V3',basis[0])
