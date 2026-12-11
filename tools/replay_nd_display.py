#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Execute the actual final display kernel with the PPU-generated bank and
8192-entry LUT, holding the input HDR constant.
"""
import argparse, json, os, shutil, struct, subprocess
from pathlib import Path
from nd_original_post_fixture import fixture
def run(elf,bank,lut,objdump,cxx,out):
    ranges=[(0xc0,0x604)]
    with fixture(elf,"PostProcessing",ranges,"nd_spu_display_fixture.cpp",objdump,cxx) as (t,exe,job):
        records={}
        for area,vals in json.loads(bank.read_text()).items():
            for name,rgb in [('black',(0.,0.,0.)),('grey',(.18,.18,.18)),('red',(1.,0.,0.)),('green',(0.,1.,0.)),('blue',(0.,0.,1.)),('fire',(10.,3.,1.)),('bright-fire',(30.,4.,.25)),('snow',(.4,.52,.82))]:
                for disable in [False,True]:
                    p=vals.copy()
                    if disable:p[2]=0.
                    byte=int(subprocess.check_output([str(exe),str(job),str(lut),*map(str,rgb),*map(str,p)],text=True),16)
                    rr,gg,bb=(byte>>16)&255,(byte>>8)&255,byte&255
                    print(area,name,'desaturation',p[2],'native pixel %08x'%byte,'RGB',rr,gg,bb)
                    records[area+'-'+name+('-disabled' if disable else '')]=dict(bank=p,input=rgb,output=[rr,gg,bb])
        if out:out.write_text(json.dumps(records,indent=1)+'\n')
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('elf',type=Path);p.add_argument('bank',type=Path);p.add_argument('lut',type=Path);p.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump');p.add_argument('--cxx',default=os.environ.get('CXX')or'/usr/bin/c++');p.add_argument('--emit',type=Path)
    a=p.parse_args();run(a.elf,a.bank,a.lut,a.objdump,a.cxx,a.emit)
