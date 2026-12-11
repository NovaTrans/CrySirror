#!/usr/bin/env python3
"""Run original forward fog-bank setup for real effect settings in a private
PPU guest. This is the ParticleBuild ordinary-material bank, not the separate
post fog program, and not a live capture of scene blending."""
from pathlib import Path
import argparse, hashlib, json, shutil, struct, subprocess, tempfile, time
from replay_nd_particle_blend import Monitor
from audit_nd_render_graph import EXPECTED

def run(elf,settings,qemu,save=None):
    e=elf.read_bytes(); assert hashlib.sha256(e).hexdigest()==EXPECTED
    b=settings.read_bytes();u=lambda i:struct.unpack_from('>I',b,i)[0];r=u(16)
    records={u(r+8+8*i):u(r+12+8*i) for i in range(u(r+4))}
    ph=struct.unpack_from('>Q',e,32)[0];stride,count=struct.unpack_from('>HH',e,54)
    seg=[struct.unpack_from('>IIQQQQQQ',e,ph+i*stride)for i in range(count)]
    def va(a,n):
        o=next(x[2]+a-x[3]for x in seg if x[0]==1 and x[3]<=a<=x[3]+x[5]-n)
        return e[o:o+n]
    # Registry metadata links the FP rows to this bank's exact byte offsets.
    for addr,offset in [(0xe1768c,0),(0xe176a8,16),(0xe176c4,48),(0xe176e0,32)]:
        assert struct.unpack('>II',va(addr+8,8))==(2<<16,offset)
    with tempfile.TemporaryDirectory(prefix='uc2-fog-bank-')as tmp:
        path=Path(tmp)/'g';v=subprocess.Popen([qemu,'-M','pseries','-cpu','power8','-smp','1','-m','256','-S','-display','none','-nodefaults','-nic','none','-serial','none','-monitor','none','-gdb',f'unix:{path},server=on,wait=off'],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        try:
            for i in range(150):
                if v.poll() is not None:raise RuntimeError(v.stderr.read())
                if path.exists():break
                time.sleep(.02)
            g=Monitor(path)
            try:
                start,stop,toc,src,out=0x7588d0,0x758980,0xdcd724,0x2000000,0x2010000
                g.write(start,va(start,stop+4-start));g.write(0x759388,va(0x759388,20))
                g.write(toc-0x7f6c,va(toc-0x7f6c,0x58));g.ok(f'Z0,{stop:x},4')
                for key,disable in [(0xf8cd5e96,False),(0xc26c65c1,False),(0xf8cd5e96,True)]:
                    p=records[key];g.write(src+0x1b0,b[p+0x1b0:p+0x1fc])
                    if disable:g.word(src+0x1bc,0)
                    g.write(out,bytes(64))
                    for j,n in [(27,src),(30,toc),(31,out),(64,start),(65,(1<<63)|(1<<13))]:g.ok(f'P{j:x}={n:016x}')
                    g.cmd('c');assert int(g.cmd('p40'),16)==stop
                    vals=struct.unpack('>16f',g.read(out,64));read=lambda off:struct.unpack_from('>f',b,p+off)[0]
                    dis,hr,fr=read(0x1c4),read(0x1cc),read(0x1f8);c=struct.unpack('>f',va(toc-0x7f6c,4))[0]
                    expected={0:c/dis,1:-read(0x1c0)*c/dis,2:-1/hr,3:1+read(0x1c8)/hr,6:-1/fr,7:1+read(0x1f4)/fr,8:0. if disable else read(0x1d0),9:1. if disable else 1-read(0x1d0),12:read(0x1b0),13:read(0x1b4),14:read(0x1b8),15:read(0x1d8)*.5}
                    assert all(abs(vals[i]-n)<=1e-5*max(abs(n),1)for i,n in expected.items())
                    if save and key==0xf8cd5e96 and not disable:
                        save.write_text(json.dumps({"group":2,"record":hex(key),"range":vals[0:4],"height":vals[4:8],"density":vals[8:12],"color":vals[12:16]},indent=2)+"\n")
                    print(f'{key:08x} disabled-control={disable} RANGE={vals[:4]} HEIGHT.zw={vals[6:8]} DENSITY.xy={vals[8:10]} COLOR.rgb={vals[12:15]}')
            finally:g.sock.close()
        finally:v.terminate();v.wait(timeout=6)

if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__);a.add_argument('eboot',type=Path);a.add_argument('render_settings_bin',type=Path);a.add_argument('--qemu',default=shutil.which('qemu-system-ppc64'));a.add_argument("--train-bank",type=Path);o=a.parse_args();run(o.eboot,o.render_settings_bin,o.qemu,o.train_bank)
