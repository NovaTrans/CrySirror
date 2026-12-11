#!/usr/bin/env python3
"""Compare the native post-job coefficient producer to the host Hable formula.
Runs the original PPU byte sequence and original pow on installed area records.
Also checks the default display LUT. This is not a live PS3 frame."""
import argparse,hashlib,json,math,shutil,struct,subprocess,tempfile,time
from pathlib import Path
from audit_nd_render_graph import EXPECTED
from replay_nd_particle_blend import Monitor

def run(elf,settings,qemu,banks=None,kernel_out=None,display_out=None,display_lut=None):
    e=elf.read_bytes();assert hashlib.sha256(e).hexdigest()==EXPECTED
    ph=struct.unpack_from('>Q',e,32)[0];size,count=struct.unpack_from('>HH',e,54)
    seg=[struct.unpack_from('>IIQQQQQQ',e,ph+i*size)for i in range(count)]
    def va(a,n):
        s=next(s for s in seg if s[0]==1 and s[3]<=a<=s[3]+s[5]-n);i=s[2]+a-s[3];return e[i:i+n]
    word=lambda a:struct.unpack('>I',va(a,4))[0]
    # Registry order is recovered from the arguments (code, length, name)
    # to 8D4C98 and the five AB8F24 destination descriptors, not from
    # reading a neighbouring name in a raw string table.
    reg_toc=word(0xe10a68)
    expected=[('BrightPass',0xc23c00,0x1710),('Bloom',0xc25380,0x3c10),('Upsample',0xc29000,0x1f90),('PostProcessing',0xc19500,0x8190),('MotionBlur',0xc21700,0x2490)]
    for j,(key,address,length) in enumerate(expected):
        loc=reg_toc-32420+j*12
        assert (word(loc),word(loc+4),va(word(loc+8),len(key)+1))==(address,length,key.encode()+b'\0')
        print('context handle',j*8,'runtime registry +',896+j*32,key,hex(address),hex(length))
    b=settings.read_bytes();u=lambda i:struct.unpack_from('>I',b,i)[0]
    r=u(16);records={u(r+8+8*i):u(r+12+8*i)for i in range(u(r+4))}
    with tempfile.TemporaryDirectory(prefix='uc2-post-curve-')as tmp:
        path=Path(tmp)/'g';p=subprocess.Popen([qemu,'-M','pseries','-cpu','power8','-smp','1','-m','256','-S','-display','none','-nodefaults','-nic','none','-serial','none','-monitor','none','-gdb',f'unix:{path},server=on,wait=off'],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        try:
            for _ in range(200):
                if p.poll() is not None:raise RuntimeError(p.stderr.read())
                if path.exists():break
                time.sleep(.02)
            g=Monitor(path)
            try:
                for a,n in [(0xc9230,0x438),(0x7808b0,0x190),(0x784120,0x20),(0x782b58,0xde0),(0xaba000,0x16000),(0xaea000,0x900),(0xe0f000,0xd380),(0xd96000,0x9000),(0xdc6000,0x12000)]:g.write(a,va(a,n))
                src,opts,out=0x2200000,0x2210000,0x2220000
                stop=0x78358c
                for ex in [stop,0x300,0x400,0x600,0x700,0x800,0xf20]:g.ok(f'Z0,{ex:x},4')
                def execute(pc,end,registers):
                    g.ok(f'Z0,{end:x},4')
                    for i,v in [(1,0x2100000),(2,0xe17d38),(64,pc),(65,1<<63|1<<25|1<<13),(67,0x2000000),*registers]:g.ok(f'P{i:x}={v:016x}')
                    g.cmd('c');v=int(g.cmd('p40'),16)
                    if v!=end:
                        g.write(0x2600000,bytes.fromhex('7c7a02a6'));g.ok('P40=0000000002600000');g.cmd('s');raise RuntimeError(f'guest exception {v:x}, SRR0='+g.cmd('p3'))
                    g.ok(f'z0,{end:x},4')
                toc=word(0xe10828);flags=word(toc-32548)
                assert flags==0xe9b5f0
                execute(0xc9230,0xc9668,[(3,flags)])
                assert g.read(flags+120,2)==bytes([1,1])
                # Verify the actual global behind the shaft read, not an unrelated
                # object with the same +0x38c field. Poison before re-running the
                # constructor so zero-initialized private RAM cannot fake a store.
                world_toc=word(0xe0fe08)
                assert flags==word(world_toc-32740)==word(word(0xe10874)-8154*4)
                g.write(flags+908,struct.pack('>f',29.))
                execute(0xc9230,0xc9668,[(3,flags)])
                shaft_default=struct.unpack('>f',g.read(flags+908,4))[0]
                assert shaft_default==0.
                for a,n in [(0x6bd30,0x60),(0x6c00c,0x18),(0x6c0a8,0x1c),(world_toc-32768,0x800),(word(world_toc-31628),16)]:
                    g.write(a,va(a,n))
                area_source=word(world_toc-32496)
                # Retain actual packaged area noise, compare independent overrides
                # in exactly the same code slice. Stop before the texture/RSX helper.
                for scene,key in [('tanker',0xf8cd5e96),('title',0xc26c65c1)]:
                    noise=struct.unpack_from('>f',b,records[key]+0x1d8)[0]
                    for nval,sv,cat in [(noise,shaft_default,78 if noise>1e-4 else 77),
                                         (noise,1.,80 if noise>1e-4 else 79),
                                         (0.,0.,77),(0.,1.,79)]:
                        g.write(area_source+0x1d8,struct.pack('>f',nval))
                        g.write(flags+908,struct.pack('>f',sv))
                        execute(0x6bd30,0x6c020 if nval>1e-4 else 0x6bd88,
                                [(26,flags),(27,src),(30,world_toc)])
                        got=int(g.cmd('p1d'),16);assert got==cat,(scene,nval,sv,got)
                        print('real 6B2B8 composite category',scene,'area noise',nval,
                              'shaft global',sv,'->',got)
                g.write(flags+908,struct.pack('>f',shaft_default))
                gamma=struct.unpack('>3f',g.read(flags+656,12))
                print('retail defaults SPU post/frame delay = 1/1; display controls',gamma)
                # Global renderer options are not area records. Original caller
                # reads these exact three floats; force the LUT reinitialization
                # via the real cache invalidation before calling it.
                obj,lut=0x2240000,0x2250000
                g.word(obj+72,lut);g.write(obj+76,struct.pack('>3f',-1.,-1.,-1.))
                execute(0x784120,0x784138,[(30,toc),(31,obj)])
                curve=b''.join(g.read(lut+i,512)for i in range(0,8192,512))
                def code(x):
                    u=12.92*x if x<=.0031308 else 1.055*x**(1/2.4)-.055
                    return min(255,max(0,round(255*u)))
                if display_lut:display_lut.write_bytes(curve)
                diffs=[v-code(i/8191)for i,v in enumerate(curve)]
                assert gamma==(50.,100.,0.) and max(map(abs,diffs))<=1
                print('original 8192-entry display LUT vs rounded sRGB: range',min(diffs),max(diffs),'at 0/18%/50%/100%',[(i,curve[i],code(i/8191)) for i in (0,1474,4095,8191)])
                for name,key in [('tanker',0xf8cd5e96),('title',0xc26c65c1)]:
                    ptr=records[key];g.write(src,b[ptr:ptr+0xa00]);g.write(out,bytes(0x180))
                    # Live FPR inputs and the affine are populated by the native
                    # instructions, not injected pre-computed coefficients.
                    for i,v in [(1,0x2100000),(2,0xe17d38),(27,opts),(28,src),(30,word(0xe10828)),(31,out),(64,0x7833fc),(65,1<<63|1<<25|1<<13),(67,0x2000000)]:g.ok(f'P{i:x}={v:016x}')
                    g.cmd('c');pc=int(g.cmd('p40'),16);assert pc==stop,(hex(pc),hex(int(g.cmd('p43'),16)))
                    gain,lift,coeff=struct.unpack('>3f',g.read(out+52,12)),struct.unpack('>3f',g.read(out+64,12)),struct.unpack('>5f',g.read(out+76,20))
                    w,a,b1,c,d,ee,f,bias=struct.unpack_from('>8f',b,ptr+0x4d0)
                    h=lambda x:(x*(a*x+c*b1)+d*ee)/(x*(a*x+b1)+d*f)-ee/f
                    aa,bb,cc,dd,ff=coeff
                    compact=lambda x:aa+(bb*x+cc)/(x*(x+dd)+ff)
                    grid=[0.,.01,.18,.5,1.,2.,5.,10.,20.,100.]
                    delta=max(abs(compact(x)-h(2**bias*x)/h(w))for x in grid)
                    assert delta<5e-6,(coeff,delta)
                    print(name,hex(key),'gain',gain,'offset',lift,'native five',coeff,'max error pre-clamp',delta)
                    # The caller gets exposure from the retained exposure manager
                    # +344. For method 0 this is 2^area EV, before global image
                    # adjustments; keep this explicit and do not fake metering.
                    if u(ptr+0x4b0)==0:
                        manager=0x2260000;actual_src=word(toc-32552)
                        g.write(actual_src,b[ptr:ptr+0xa00])
                        ev=struct.unpack_from('>f',b,ptr+0x4bc)[0]
                        g.write(manager+344,struct.pack('>f',2**ev))
                        execute(0x78326c,0x783314,[(26,out),(29,manager),(30,toc),(31,out)])
                        cb=struct.unpack('>9f',g.read(out+168,36))
                        print('native bank +168..+200: ',cb,'manual EV input:',ev)
                        radius,falloff=struct.unpack('>If',g.read(flags+124,8))
                        kernels=struct.unpack('>9f',g.read(out+204,36))
                        assert radius<=8 and abs(kernels[0]+2*sum(kernels[1:])-1.)<1e-6,(radius,kernels)
                        exposure=struct.unpack('>f',g.read(out+40,4))[0]
                        # 1C18..1C50 of the actual Upsample SPU uses 3.89 / bank[40].
                        if display_out is not None:
                            execute(0x783314,0x78331c,[(28,src),(31,out)])
                            display_out[name]=list(struct.unpack('>14f',g.read(out+40,56)))
                        if kernel_out is not None:
                            # The value behind -32544 (frame scale) and the four
                            # camera-vector lanes are explicitly controlled in this fixture;
                            # the tunable coefficients themselves come from the retail ctor.
                            frame_scale=word(toc-32544)
                            g.write(frame_scale,struct.pack('>f',1.0))
                            execute(0x783314,0x78339c,[(27,flags),(28,src),(30,toc),(31,out)])
                            mot=struct.unpack('>8f',g.read(out+120,32))
                            kernel_out[name]=dict(radius=radius,control=falloff,weights=list(kernels),post=list(cb[6:]),exposure=exposure,motion_native_frame_scale_one=list(mot))
                            print('motion bank+120,+136 with controlled unit frame scale',mot)

                        print('native final exposure at +40',exposure)
                        print('symmetric Gaussian radius/control',radius,falloff,'native bank +204:',kernels)
                        if banks is not None:banks[name]=list(cb)
                    print('curve at',grid,':',[round(compact(x),6)for x in grid])
            finally:g.sock.close()
        finally:p.terminate();p.wait(timeout=5)

if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__);ap.add_argument('elf',type=Path);ap.add_argument('settings',type=Path);ap.add_argument('--qemu',default=shutil.which('qemu-system-ppc64'));ap.add_argument('--emit-display',type=Path);ap.add_argument('--emit-lut',type=Path);ap.add_argument('--emit-banks',type=Path);ap.add_argument('--emit-spatial',type=Path);a=ap.parse_args();banks={};spatial={};display={};run(a.elf,a.settings,a.qemu,banks,spatial,display,a.emit_lut)
    if a.emit_display:a.emit_display.write_text(json.dumps(display)+'\n')
    if a.emit_banks:a.emit_banks.write_text(json.dumps(banks)+'\n')
    if a.emit_spatial:a.emit_spatial.write_text(json.dumps(spatial)+'\n')
