#!/usr/bin/env python3
"""Execute BCAS20097's original post-fog producer (through its sky-bank store).
An identity camera and a separately supplied height are fixture inputs; real
render-setting records are read unchanged. No host shader or frame capture."""
import argparse,hashlib,struct,subprocess,tempfile,time,shutil,math,json
from pathlib import Path
from replay_nd_particle_blend import Monitor
from audit_nd_render_graph import EXPECTED
def run(elf,settings,qemu):
    e=elf.read_bytes();assert hashlib.sha256(e).hexdigest()==EXPECTED
    b=settings.read_bytes();u=lambda i:struct.unpack_from('>I',b,i)[0];r=u(16)
    records={u(r+8+8*i):u(r+12+8*i)for i in range(u(r+4))}
    ph=struct.unpack_from('>Q',e,32)[0];stride,count=struct.unpack_from('>HH',e,54)
    seg=[struct.unpack_from('>IIQQQQQQ',e,ph+i*stride)for i in range(count)]
    def va(a,n):
        k=next(x for x in seg if x[0]==1 and x[3]<=a<=x[3]+x[5]-n);i=k[2]+a-k[3];return e[i:i+n]
    word=lambda a:struct.unpack('>I',va(a,4))[0]
    def vec(v):return struct.pack('>4f',*v)
    with tempfile.TemporaryDirectory(prefix='uc2-real-post-fog-')as tmp:
        path=Path(tmp)/'g';p=subprocess.Popen([qemu,'-M','pseries','-cpu','power8','-smp','1','-m','256','-S','-display','none','-nodefaults','-nic','none','-serial','none','-monitor','none','-gdb',f'unix:{path},server=on,wait=off'],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        try:
            for _ in range(200):
                if p.poll() is not None:raise RuntimeError(p.stderr.read())
                if path.exists():break
                time.sleep(.02)
            g=Monitor(path)
            try:
                # All functions are unmodified, including the original matrix
                # accessor and the executable's embedded libm used by the bank.
                for a,n in [(0x77c374,0x8dc),(0x10664,0x34),(0x11fa48,0x20),(0xaba000,0x8000),(0xaea000,0x900),(0xe10000,0xc380),(0xdc6000,0x12000)]:
                    g.write(a,va(a,n))
                toc=word(0xe10824);src=word(toc-32620);out=word(toc-32688);ctx=word(toc-32680);cam=0x2180000
                g.word(ctx+768,cam);identity=struct.pack('>16f',*[float(i%5==0)for i in range(16)])
                g.write(cam+16,identity);g.write(cam+144,identity);g.write(cam+144+10*4,struct.pack(">f",1.0001));g.write(cam+144+14*4,struct.pack(">f",-.10001))
                opts=word(toc-32656);stop=0x77cb0c;g.ok(f'Z0,{stop:x},4')
                for ex in (0x300,0x400,0x600,0x700,0x800,0xf20):g.ok(f'Z0,{ex:x},4')
                for key,height,disable,gain in [(0xf8cd5e96,0.,False,None),(0xf8cd5e96,-150.,False,None),(0xf8cd5e96,0.,True,None),(0xc26c65c1,0.,False,None),(0xf8cd5e96,0.,False,2.),(0xf8cd5e96,0.,False,.5),(0xf8cd5e96,-149.,False,None)]:

                    o=records[key];g.write(src,b[o:o+0xa00]);g.write(cam+384,vec([0.,height,0.,1.]));g.word(opts+476,int(disable))
                    # Additional matched inverse-view translation; -150 above changes only the
                    # independent camera-height input and is a deliberate isolated control.
                    g.write(cam+16+13*4,struct.pack(">f",height if height==-149. else 0.))
                    if gain is not None:g.write(src+0x1bc,struct.pack(">f",gain))
                    g.write(out+512,bytes(176))
                    for i,v in [(1,0x2100000),(2,0xe17d38),(64,0x77c374),(65,1<<63|1<<25|1<<13),(67,0x2280000)]:g.ok(f'P{i:x}={v:016x}')
                    try:g.cmd('c')
                    except TimeoutError:
                        g.sock.sendall(b'\x03');time.sleep(.12);g.sock.recv(4096);g.sock.sendall(b'+')
                        raise RuntimeError('guest stopped at PC '+g.cmd('p40')+' LR '+g.cmd('p43')+' MSR '+g.cmd('p41'))
                    pc=int(g.cmd('p40'),16);assert pc==stop,(hex(pc),hex(int(g.cmd('p43'),16)))
                    outvals={hex(i):struct.unpack('>4f',g.read(out+i,16))for i in [272,288,304,320,1792,512,528,544,576,592,640,656,672]}
                    assert all(math.isfinite(x)for v in outvals.values()for x in v),outvals
                    assert tuple(outvals["0x280"])==struct.unpack_from(">4f",b,o+0x3d0)
                    expected=0. if disable else struct.unpack_from(">f",b,o+0x3f0)[0]
                    assert abs(outvals["0x2a0"][0]-expected)<1.e-6
                    if height==-150.:assert 0.<outvals["0x200"][0]<=1.
                    print(hex(key),height,'external veto',disable,'geometry override',gain,json.dumps(outvals),flush=True)
            finally:g.sock.close()
        finally:p.terminate();p.wait(timeout=5)
if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__);a.add_argument('elf',type=Path);a.add_argument('settings',type=Path);a.add_argument('--qemu',default=shutil.which('qemu-system-ppc64'));o=a.parse_args();run(o.elf,o.settings,o.qemu)
