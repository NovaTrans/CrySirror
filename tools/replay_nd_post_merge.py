#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Run the final post job preparatory 6B40 and 6F0 kernels with independent
half- and full-resolution inputs. In-focus fixture, before the display curve.
"""
import argparse, json, os, shutil, struct, subprocess
from pathlib import Path
from nd_original_post_fixture import fixture
def run(elf,objdump,cxx,out):
    ranges=[(0x6f0,0xd9c),(0x6b40,0x7444)]
    with fixture(elf,"PostProcessing",ranges,"nd_spu_post_merge_fixture.cpp",objdump,cxx) as (t,exe,job):
        records={}
        full=(.8,.2,.1,.7); low=(.05,.15,.35,.3)
        for name,l,h in [('both',low,full),('black-low',(.0,.0,.0,.3),full),('no-coverage',(*low[:3],0.),full),('full-coverage',(*low[:3],1.),full),('lower-full-red',low,(.4,*full[1:])),('change-full-fourth',low,(*full[:3],.25)),('isolated-half-texel',low,full),('high-low-blue',(.05,.15,2.,.3),full)]:
            lh,hh=struct.pack('>4e',*l).hex(),struct.pack('>4e',*h).hex()
            subprocess.run([str(exe),str(job),lh[:8],lh[8:],hh[:8],hh[8:],str(t/'dst'),*(['impulse'] if name=='isolated-half-texel' else [])],check=True)
            b=(t/'dst').read_bytes(); center=struct.unpack_from('>6f',b,(7*64+25)*24)
            records[name]=dict(half=l,full=h,center=center);print(name,'half',l,'full',h,'=> RGB, depth and two blur radii',center)
            # All (x,y) correspond to full-resolution tile coordinates.
            if name=='isolated-half-texel':
                peak=max((struct.unpack_from('>f',b,(y*64+x)*24)[0],x,y)for y in range(20)for x in range(64))
                print('impulse peak',peak); records[name]['grid']=[]
                for y in range(6,16):
                    line=[struct.unpack_from('>4f',b,(y*64+x)*24) for x in range(27,39)]
                    records[name]['grid'].extend(line)
                    print(y,[round(v[0],5)for v in line])
        if out:out.write_text(json.dumps(records,indent=1)+'\n')
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('elf',type=Path);p.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump');p.add_argument('--cxx',default=os.environ.get('CXX')or'/usr/bin/c++');p.add_argument('--emit',type=Path)
    a=p.parse_args();run(a.elf,a.objdump,a.cxx,a.emit)
