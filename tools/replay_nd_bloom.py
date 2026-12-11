#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Execute the original 160x90 SPU Bloom spatial stage on known fixtures.
Not the initial brightpass or the final display blend. Uses game-free inputs.
"""
import argparse, json, os, shutil, struct, subprocess
from pathlib import Path
from nd_original_post_fixture import fixture
def run(elf,bank,objdump,cxx,out):
    ranges=[(0x2de0,0x2ecc),(0x3000,0x30f4),(0xec0,0x14d4),(0x3200,0x32c4),(0x33c0,0x348c),(0x2480,0x2d9c)]
    with fixture(elf,"Bloom",ranges,"nd_spu_bloom_fixture.cpp",objdump,cxx) as (t,exe,job):
        # A80 packs its glow stream with a 1e-4 lower clamp, then truncates
        # mantissas to half. All-zero half words are outside this source ABI.
        floor=struct.unpack('>e',((struct.unpack('>I',struct.pack('>f',1e-4))[0]-0x38000000)>>13).to_bytes(2,'big'))[0]
        V=(10.,3.,1.,1.);Z=(floor,)*4
        records={}
        for area,p in json.loads(bank.read_text()).items():
            for shape in ['dark','constant','impulse','edge']:
                tile=b''.join(struct.pack('>4e',*(V if (shape=='constant' or (shape=='impulse' and x==80 and y==45) or (shape=='edge' and x>=80))else Z))for y in range(90)for x in range(160))
                (t/'src').write_bytes(tile)
                subprocess.run([str(exe),str(job),*map(str,p['weights']+p['post']),str(t/'src'),str(t/'dst')],check=True)
                b=(t/'dst').read_bytes();assert len(b)==90*160*8
                def pix(x,y):return struct.unpack_from('>4e',b,(y*160+x)*8)
                key=area+'-'+shape
                records[key]=dict(center=pix(80,45),x=[pix(x,45) for x in range(69,92)],y=[pix(80,y)for y in range(34,57)],boundary=[pix(x,y)for x,y in ((0,0),(159,89),(0,45),(159,45))])
                print(key,'center',pix(80,45),'axis red',[round(pix(x,45)[0],7) for x in (72,76,79,80,81,84,88,89)],'outside',pix(0,0))
        if out:out.write_text(json.dumps(records,indent=1)+'\n')
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('elf',type=Path);p.add_argument('spatial_bank',type=Path);p.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump');p.add_argument('--cxx',default=os.environ.get('CXX')or'/usr/bin/c++');p.add_argument('--emit',type=Path)
    a=p.parse_args();run(a.elf,a.spatial_bank,a.objdump,a.cxx,a.emit)
