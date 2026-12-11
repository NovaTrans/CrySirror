#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Run the retail SPU BrightPass inner job on uniform or 2×2 periodic RGBA16F control tiles.
The PPU bank must come from replay_nd_post_curve.py --emit-banks. No game
bytes are stored in the repository. This does not run remaining SPU jobs."""
import argparse,hashlib,json,os,re,shutil,struct,subprocess,tempfile
from pathlib import Path
from audit_nd_render_graph import EXPECTED
def run(elf,banks,objdump,cxx,emit):
    golden=[]
    glow=lambda result:struct.unpack('>4e',bytes.fromhex(result.split('output glow:')[1].strip()))
    data=elf.read_bytes();assert hashlib.sha256(data).hexdigest()==EXPECTED
    ph=struct.unpack_from('>Q',data,32)[0];step,count=struct.unpack_from('>HH',data,54)
    sg=[struct.unpack_from('>IIQQQQQQ',data,ph+k*step) for k in range(count)]
    def va(a,n):
        s=next(s for s in sg if s[0]==1 and s[3]<=a<=s[3]+s[5]-n);i=s[2]+a-s[3];return data[i:i+n]
    addr,n,name=struct.unpack('>3I',va(0xdd1bac,12));assert va(name,11)==b'BrightPass\0'
    core=va(addr,n);assert hashlib.sha256(core).hexdigest()=='cab19abd9534b15d240f1d8b35f8f738165f2308a5022a1495f0f2d02575bb04'
    tpl=Path(__file__).with_name('nd_spu_brightpass_fixture.cpp').read_text()
    with tempfile.TemporaryDirectory(prefix='nd-spu-brightpass-')as t:
        t=Path(t);job=t/'job.bin';job.write_bytes(core)
        dis=subprocess.check_output([objdump,'-D','-b','binary','-m','spu','-EB',str(job)],text=True)
        prog={};ops=set(re.findall(r'OP_(\w+)',tpl))
        for line in dis.splitlines():
            m=re.match(r'^\s*([0-9a-f]+):\s+(?:[0-9a-f]{2} ){4}\s*([a-z0-9]+)\s*([^#]*)',line)
            if not m or not (0x480<=int(m[1],16)<0x9c0 or 0xa80<=int(m[1],16)<0xd58):continue
            op=m[2];args=tuple(int(v,0)for v in re.findall(r'(?<!\w)-?(?:0x[\da-f]+|\d+)',m[3]))
            prog[int(m[1],16)]=(op,args);ops.add(op)
        (t/'brightpass-local.inl').write_text('enum {none,'+','.join('OP_'+v for v in sorted(ops))+'};\nvoid init(){\n'+''.join('I[0x%x/4]={OP_%s,%s};\n'%(pc,op,','.join(map(str,ar)))for pc,(op,ar)in prog.items())+'}\n')
        (t/'probe.cpp').write_text(tpl);exe=t/'probe'
        subprocess.run([cxx,'-std=c++17','-O2',str(t/'probe.cpp'),'-o',str(exe)],check=True)
        for area,bank in json.loads(banks.read_text()).items():
            # Original dispatcher 10D8..11BC repacks job bank +168..188
            # into two aligned vectors at call 480. Bytes after the third
            # component are padding here (callee never reads them).
            args=[*bank[:3],0.,*bank[3:6],0.]
            for rgba in [(0.,0.,0.,1.),(.03,.03,.03,1.),(.08,.08,.08,1.),(1.,1.,1.,1.),(10.,3.,1.,1.),(10.,3.,1.,0.),(30.,10.,1.,1.)]:
                v=struct.pack('>4e',*rgba).hex()
                result=subprocess.check_output([str(exe),str(job),v[:8],v[8:],*map(str,args)],text=True)
                x=re.search(r'output 20800: ([0-9a-f ]+) output 30800: ([0-9a-f ]+)',result)
                bright=struct.unpack('>4f',bytes.fromhex(x[1]));down=bytes.fromhex(x[2]);assert down==bytes.fromhex(v)*2,(area,rgba,down.hex())
                if area=='tanker':
                    low=rgba[0]<.061
                    # Independent check for these controlled colours, which are
                    # well away from the switching luminance. This area has
                    # exponent 1 in this stage; do not apply this formula to
                    # all original records.
                    want=[0. if low else h*bank[1]*bank[3] for h in struct.unpack('>4e',bytes.fromhex(v))]
                    assert max(abs(a-b)for a,b in zip(bright,want))<.00015,(bright,want)
                golden.append(dict(area=area,inputs=[rgba]*4,banks=args,bright=bright,scene=struct.unpack('>4e',down[:8]),glow=glow(result)))
                print(area,rgba,'first output',tuple(round(z,7)for z in bright),'second tile preserves RGBA16F',down[:8].hex())
            # Spatially distinct samples repeated over a true 256x24 tile:
            # single-emissive impulse; below/above threshold for each colour;
            # independent alpha and neutral exactly representable halfs.
            for tile in [
                [(8,2,1,1),(0,0,0,0),(0,0,0,0),(0,0,0,0)],
                [(0.25,0,0,0)]*4,[(0,0.25,0,0)]*4,[(0,0,0.25,0)]*4,
                [(.01,.05,.3,0),(0,.001,.1,1),(.05,.025,.05,1),(0,.1,.8,0)],
                [(1,1,1,0),(2,2,2,1),(3,3,3,0),(4,4,4,1)],
                [(0.0615234375,)*3+(1,)]*4,[(0.06158447265625,)*3+(1,)]*4
            ]:
                halves=[struct.pack('>4e',*v).hex()for v in tile]
                words=[w for h in halves for w in (h[:8],h[8:])]
                result=subprocess.check_output([str(exe),str(job),'0','0',*map(str,args),*words],text=True)
                x=re.search(r'output 20800: ([0-9a-f ]+) output 30800: ([0-9a-f ]+)',result)
                bright=struct.unpack('>4f',bytes.fromhex(x[1]));scene=struct.unpack('>4e',bytes.fromhex(x[2])[:8])
                print(area,'2x2',tile,'bright',bright,'scene',scene)
                golden.append(dict(area=area,inputs=tile,banks=args,bright=bright,scene=scene,glow=glow(result)))
    if emit: emit.write_text(json.dumps(golden,indent=1)+'\n')
if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__);a.add_argument('elf',type=Path);a.add_argument('banks',type=Path);a.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump');a.add_argument('--cxx',default=os.environ.get('CXX')or'/usr/bin/c++');a.add_argument('--emit-fixtures',type=Path);o=a.parse_args();run(o.elf,o.banks,o.objdump,o.cxx,o.emit_fixtures)
