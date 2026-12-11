#!/usr/bin/env python3
"""Bounded replay of installed ParticleBuild's uniform-bank initialization and
VP read. The control replaces only that one initialized vector before repeating
the original lookup; it does not claim a complete tanker frame or DMA stream."""
from pathlib import Path
import argparse, hashlib, operator, re, shutil, struct, subprocess
from audit_nd_particle_post import PAK

SHA='021a9b6b6d561274e8d5ed07d791399b47b9c32d47826e1fd0eacdf028e0e0a1'
def run(job,elf,pak,objdump):
    b=job.read_bytes();assert hashlib.sha256(b).hexdigest()==SHA
    e=elf.read_bytes();assert hashlib.sha256(e).hexdigest()=='dc31f822fc68e31f1afc2b99f77b389faacbdb5c7066fa203373cb877d43c8dd'
    semantic,_,group,offset,size,_,dyn=struct.unpack_from('>7I',e,0xe17c74-0x10000)
    assert e[semantic-0x10000:].startswith(b'radialLength\0') and (group,offset,size,dyn)==(6<<16,64,16,1)
    p=PAK(pak);t,=p.items['MATERIAL_TABLE_1'];u=p.u32;h=p.u16
    mat,=(m for m in (u(u(t+32)+4*i)for i in range(u(t+12))) if p.text(u(m))=='general/particles/smoke-billow/default')
    ps=u(u(mat+16));d=u(ps+16);tab=u(d+20)
    row,=(j for j in range(h(d+10))if h(tab+16*j+6)==1 and p.text(u(tab+16*j+8))=='radialLength')
    assert (row,h(tab+16*row),h(tab+16*row+2))==(3,466,0)
    # 7A1E90 resolves this registry record; 7A1BB4 selects dynamic VP table
    # (row[+6]==0,registry[+24]==1); 7A0EF0 encodes the compact 4-byte row.
    cmd=struct.pack('>BBH',group>>16,row,offset)
    dis=subprocess.check_output([objdump,'-D','-b','binary','-m','spu','-EB',str(job)],text=True)
    ops={int(k,16):(m,[int(x.replace('$',''),0)for x in re.findall(r'\$\d+|-?0x[0-9a-f]+|-?\d+',args.split('#')[0])]) for k,m,args in re.findall(r'^\s*([0-9a-f]+):\s+(?:[a-f0-9]{2} ){3}[a-f0-9]{2}\s+(\w+)[ \t]*([^\n]*)',dis,re.M)}
    mem=bytearray(0x40000);base=0x4000;mem[base:base+len(b)]=b
    r=[bytes(16) for _ in range(128)]
    SP=0x38000;ctx=0x25600;orig_rows=0x29000;commands=0x2a000;arg=0x2b000
    pack=lambda v,w=4:(v%(1<<(8*w))).to_bytes(w,'big')
    splat=lambda v:pack(v)*4
    word=lambda n:int.from_bytes(r[n][:4],'big')
    def rows(w,f,*regs):
        return b''.join(pack(f(*(int.from_bytes(r[j][i:i+w],'big')for j in regs)),w)for i in range(0,16,w))
    def execs(pc,stop,safe):
        for n in range(300):
            if pc==stop:return n
            assert safe(pc),hex(pc)
            here=pc;op,args=ops[pc];pc+=4
            if op in ('hbr','hbrr','nop','lnop'):continue
            a,*s=args
            if op=='brsl':r[a]=splat(base+pc);pc=s[0];continue
            if op=='bi':pc=word(a)-base;continue
            if op in ('lqd','lqr','stqd','lqx'):
                address=base+s[0] if op=='lqr' else word(s[0])+word(s[1])if op=='lqx' else word(s[1])+s[0]
                address &=0x3fff0
                if op=='stqd':
                    assert SP<=address<SP+0xc00 or ctx<=address<ctx+0xb00,hex(address)
                    mem[address:address+16]=r[a]
                else:r[a]=bytes(mem[address:address+16])
                continue
            if op=='il':v=splat(s[0])
            elif op in ('ai','ori','andi','shli','rotmi','ceqbi','ceqhi'):
                i=s[1];w=1 if op=='ceqbi' else 2 if op=='ceqhi'else 4
                f={'ai':lambda a:a+i,'ori':lambda a:a|i,'andi':lambda a:a&i,'shli':lambda a:a<<(i&63),'rotmi':lambda a:a>>(-i&63),'ceqbi':lambda a:-int(a==(i%256)),'ceqhi':lambda a:-int(a==(i%65536))}[op]
                v=rows(w,f,s[0])
            elif op in ('a','or','and','clgt'):
                v=rows(4,{'a':operator.add,'or':operator.or_,'and':operator.and_,'clgt':lambda x,y:-int(x>y)}[op],*s)
            elif op=='cwd':
                addr=(word(s[1])+s[0])&12;mask=bytearray(range(16,32));mask[addr:addr+4]=bytes(range(4));v=bytes(mask)
            elif op=='shufb':
                x,y,z=(r[i]for i in s);v=bytes((x+y)[j&31]if j<128 else 0 if j<192 else 255 if j<224 else 128 for j in z)
            elif op=='selb':v=bytes((x&~z)|(y&z) for x,y,z in zip(*(r[i]for i in s)))
            elif op in ('rotqby','rotqbyi'):
                x=r[s[0]]; k=(word(s[1])if op=='rotqby'else s[1])&15;v=x[k:]+x[:k]
            elif op in ('xsbh','xshw'):
                w=2 if op=='xsbh'else 4;v=b''.join(pack(int.from_bytes(r[s[0]][i+w//2:i+w],'big',signed=True),w)for i in range(0,16,w))
            elif op=='fsm':v=b''.join(pack(-int(bool(word(s[0])&1<<(3-i))))for i in range(4))
            else:raise AssertionError((hex(here),op))
            r[a]=v
        raise AssertionError('budget exceeded')
    for j,val in [(1,SP),(87,ctx),(97,arg)]:r[j]=splat(val)
    n=execs(0xc3b8,0xc468,lambda x:0xc3b8<=x<0xc468 or 0x3320<=x<=0x3344)
    bank=struct.unpack_from('>I',mem,ctx+0xa60+4*6)[0];assert bank==SP+0x740
    value=struct.unpack_from('>4f',mem,bank+offset);assert value==(1.,1.,1.,0.)
    print('Dynamic VP compact row:',cmd.hex(),'; dynamic bank6 = SP+0x740; initialized +0x40 =',value,'(%d native setup instructions)'%n)
    # Present that same initialized group table and the real 16-byte material
    # rows to the native vertex uploader. Stop immediately before its cached /
    # uncached GCM output choice, with the exact destination and value intact.
    mem[commands:commands+4]=cmd
    mem[orig_rows:orig_rows+16*h(d+10)]=p.b[tab:tab+16*h(d+10)]
    for vector in [None,(9.,7.,3.,2.)]:
        if vector is not None:struct.pack_into('>4f',mem,bank+offset,*vector)
        for j,val in [(1,SP),(80,commands),(87,orig_rows),(88,ctx+0xa60),(90,arg),(91,ctx+112),(93,65535)]:r[j]=splat(val)
        steps=execs(0x24e0,0x25e4,lambda x:0x24e0<=x<0x25e4)
        actual=struct.unpack('>4f',r[11]);assert (word(82),actual)==(466,vector or value)
        print('C466:',actual, '('+('single input control'if vector else'original initialized bank')+', %d native upload instructions)'%steps)
    print('Not a PS3 frame. Per-emitter code may overwrite the initialized bank; establish applicable draw branch before enabling gameplay.')
if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__)
    for a in ('build_spu','eboot','particle_pak'):ap.add_argument(a,type=Path)
    ap.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump')
    o=ap.parse_args();run(o.build_spu,o.eboot,o.particle_pak,o.objdump)
