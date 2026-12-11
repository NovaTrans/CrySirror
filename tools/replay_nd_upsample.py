#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Execute native tile program Upsample against controlled independent inputs.
Not the final whole-frame display blend. Uses game-free inputs.
"""
import argparse, json, os, shutil, struct, subprocess
from pathlib import Path
from nd_original_post_fixture import fixture
def run(elf,bank,objdump,cxx,out):
    ranges=[(0xb00,0x1994)]
    with fixture(elf,"Upsample",ranges,"nd_spu_upsample_fixture.cpp",objdump,cxx) as (t,exe,job):
        records={}; Z=(.0001,)*4; scene=(.8,.2,.1,.3);glow=(3.,.9,.3,.01)
        f=lambda x:struct.unpack('>f',struct.pack('>f',x))[0]
        for area,p in json.loads(bank.read_text()).items():
            gain=f(f(3.89)/p['exposure'])
            for name,low,high in [('floor-and-floor',Z,Z),('only-low',glow,Z),('only-high',Z,scene),('both',glow,scene),('alpha-control',glow,(*scene[:3],1.)),('impulse',glow,scene)]:
                l,s=struct.pack('>4e',*low).hex(),struct.pack('>4e',*high).hex()
                subprocess.run([str(exe),str(job),l[:8],l[8:],s[:8],s[8:],str(gain),str(t/'dst'),*(['impulse'] if name=='impulse' else [])],check=True)
                b=(t/'dst').read_bytes();assert len(b)==160*36*8
                read=lambda x,y:struct.unpack_from('>4e',b,(y*160+x)*8)
                records[area+'-'+name]=dict(exposure=p['exposure'],gain=gain,low=low,high=high,center=read(80,16),grid=[read(76+x,12+y) for y in range(12)for x in range(12)])
                print(area,name,'gain',gain,'low',low,'high',high,'native output',read(80,16))
        if out:out.write_text(json.dumps(records,indent=1)+'\n')
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('elf',type=Path);p.add_argument('spatial_bank',type=Path);p.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump');p.add_argument('--cxx',default=os.environ.get('CXX')or'/usr/bin/c++');p.add_argument('--emit',type=Path)
    a=p.parse_args();run(a.elf,a.spatial_bank,a.objdump,a.cxx,a.emit)
