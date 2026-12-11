#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Run the original BCAS20097 ParticleSort on controlled native 16-byte
records, including actual child priorities from the installed tanker DC. This
tests sorting *inside* the job, not the mixer or a live console's allocator."""
import argparse, os, shutil, struct, subprocess
from pathlib import Path
from random import Random
from nd_original_post_fixture import fixture

def check(elf,dc,objdump,cxx):
    raw=dc.read_bytes()
    effects=['igc-train-wreck-tankerexplode-a/'+s+'-emitter' for s in ('blastMaster','fireballOut','fireballUp','smokeOut','emberBurst','light')]
    emit={}
    for i in range(0,len(raw)-0xac,4):
        if raw[i:i+4]!=bytes.fromhex('de5c0008'):continue
        name=struct.unpack_from('>I',raw,i+16)[0]
        if not 0<name<len(raw):continue
        label=raw[name:raw.find(b'\0',name)].decode('utf8','replace')
        if label not in effects:continue
        emit[label]=(raw[i+0x48]&15,struct.unpack_from('>H',raw,i+0x4a)[0]&127)
    assert [emit[s]for s in effects]==[(3,0),(3,1),(3,2),(3,3),(4,4),(3,5)]
    with fixture(elf,'ParticleCull',[(0xe000,0xe074)],'nd_spu_particle_key_fixture.cpp',objdump,cxx) as (tmp,exe,job):
        for slot in [0,1,37,511,0xaa25]:
            for child in [0,1,2,3,5,127,0xaa83]:
                result=subprocess.check_output([exe,job,hex(slot),hex(child)],text=True).strip()
                key=(slot&511)<<7 | (child&127)
                assert result==f'5549{key:04x}123456781234ab899080ff01',(slot,child,result,key)
        print('ParticleCull original: all 35 packed key records match; changing rank/child changes only the two claimed bytes, all others preserved.')
    with fixture(elf,'ParticleSort',[(0x2170,0x2830)],'nd_spu_particle_sort_fixture.cpp',objdump,cxx) as (tmp,exe,job):
        def run(rows,mode):
            (tmp/'in').write_bytes(b''.join(rows));subprocess.run([exe,job,str(mode),tmp/'in',tmp/'out'],check=True)
            bb=(tmp/'out').read_bytes();result=[bb[i:i+16]for i in range(0,len(bb),16)]
            def key(item):return (item[1]&15, *(item[2:4] if mode==2 else ()), item[4:8])
            assert result==sorted(rows,key=key,reverse=True),'native records or stable permutation differ'
            return result
        # Exercise only the radix routine; mode=0 is not tested as an active
        # frame selection. At this entry modes other than 2 share a digit set.
        rng=Random(197)
        for mode in (1,2):
            rows=[rng.randbytes(12)+i.to_bytes(4,'big')for i in range(256)]
            run(rows,mode)
            for which in (0,1,2,3,4,5,6,7,8,15):
                tied=[]
                for i,k in enumerate([3,9,1,3,14,3,4,2]):
                    a=bytearray(16);a[which]=k;a[13]=i;tied.append(bytes(a))
                run(tied,mode)
            # Same physical bucket and root slot, inverse-distance ordering.
            rows=[]
            for i in (1,2,3):
                pr=emit[effects[i]][1]
                rows.append(struct.pack('>BBHfII',0,1,(37<<7)|pr,float(40-10*i),0,i))
            real=run(rows,mode)
            print(('Standard'if mode==1 else'Per Emitter With Priorities'),':',[effects[int.from_bytes(r[12:16],'big')].split('/')[-1]for r in real])
        print('Both modes: 512 independent random records, 160 single-byte/tie controls, 6 installed-child records; checks compare whole 16-byte permutations, stable ties. Distances and one common root are fixture inputs, not PS3 frame captures.')
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('elf',type=Path);p.add_argument('dc',type=Path);p.add_argument('--objdump',default=shutil.which('gobjdump')or'objdump');p.add_argument('--cxx',default=os.environ.get('CXX')or'/usr/bin/c++');a=p.parse_args();check(a.elf,a.dc,a.objdump,a.cxx)
