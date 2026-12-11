#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Run the original MotionBlur pair (340, 14F0) on controlled DMA streams.
The native global bank uses unit frame scale; not a live retail frame.
"""
import argparse, json, os, shutil, struct, subprocess
from pathlib import Path
from nd_original_post_fixture import fixture
def run(elf,bank,objdump,cxx,out):
    ranges=[(0x340,0x1340),(0x14f0,0x1cb4)]
    with fixture(elf,"MotionBlur",ranges,"nd_spu_motion_fixture.cpp",objdump,cxx) as (t,exe,job):
        params=json.loads(bank.read_text())['tanker']['motion_native_frame_scale_one']
        records={}; base=(.8,.2,.1,.7); zero=(0.,)*4
        for name,scene,aux,flag in [('neutral',base,zero,0),('stronger-scene',(.4,.2,.1,.7),zero,0),('red-only',base,(1.,0.,0.,0.),0),('green-only',base,(0.,1.,0.,0.),0),('blue-only',base,(0.,0.,1.,0.),0),('fourth-only',base,(0.,0.,0.,1.),0),('neutral-flag-on',base,zero,1)]:
            S,A=struct.pack('>4e',*scene).hex(),struct.pack('>4e',*aux).hex()
            subprocess.run([str(exe),str(job),S[:8],S[8:],A[:8],A[8:],*map(str,params),str(flag),str(t/'dst')],check=True)
            data=(t/'dst').read_bytes();v=struct.unpack_from('>4e',data,(8*64+31)*8)
            print(name,'set5',scene,'set8',aux,'=>',v)
            records[name]=dict(scene=scene,aux=aux,flag=flag,center=v)
        if out:out.write_text(json.dumps(records,indent=1)+'\n')
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('elf',type=Path);p.add_argument('bank',type=Path);p.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump');p.add_argument('--cxx',default=os.environ.get('CXX')or'/usr/bin/c++');p.add_argument('--emit',type=Path)
    a=p.parse_args();run(a.elf,a.bank,a.objdump,a.cxx,a.emit)
