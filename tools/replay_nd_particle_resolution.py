#!/usr/bin/env python3
"""Verify default BCAS20097 particle target selection using the installed PPU
executable. Executes the constructor's option stores and both original getters
in private RAM: not a gameplay FIFO or proof that a given frame uses defaults."""
from pathlib import Path
from hashlib import sha256
import argparse,struct,subprocess,tempfile,time,shutil
from audit_nd_render_graph import EXPECTED
from replay_nd_particle_blend import Monitor

def run(elf,qemu):
    b=elf.read_bytes();assert sha256(b).hexdigest()==EXPECTED
    ph=struct.unpack_from('>Q',b,32)[0];step,n=struct.unpack_from('>HH',b,54)
    segments=[struct.unpack_from('>IIQQQQQQ',b,ph+i*step)for i in range(n)]
    def va(a,n):
        x=next(x for x in segments if x[0]==1 and x[3]<=a<=x[3]+x[5]-n);p=x[2]+a-x[3];return b[p:p+n]
    def word(a):return struct.unpack('>I',va(a,4))[0]
    toc=0xe17d38;mtoc=word(toc-29988);ui=word(0xe10818)
    # Enums built at 770BF8. These unambiguously label 1 and 2 as
    # 1/4 and 1/16 of the surface area, not half and quarter of the area.
    for i,name in [(-32240,b'1/4 size'),(-32236,b'1/16 size'),(-32232,b'Adaptive'),(-32228,b'Enable downsampling'),(-32224,b'Downsample mode')]:
        assert va(word(ui+i),len(name)+1)==name+b'\0'
    with tempfile.TemporaryDirectory(prefix='uc2-original-resolution-')as tmp:
        path=Path(tmp)/'monitor'
        child=subprocess.Popen([qemu,'-M','pseries','-cpu','power8','-smp','1','-m','256','-S','-display','none','-nodefaults','-nic','none','-serial','none','-monitor','none','-gdb',f'unix:{path},server=on,wait=off'],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        try:
            for _ in range(200):
                if child.poll() is not None:raise RuntimeError(child.stderr.read())
                if path.exists():break
                time.sleep(.02)
            g=Monitor(path)
            try:
                for a,n in [(toc-29988,4),(mtoc-32740,8),(0x763200,0xc8),(0x760cd0,0x130),(0x674f8,0x5c),(0x6b444,0x4c),(0x6bbf0,0x24)]:g.write(a,va(a,n))
                base=0x2300000;block=base+13696;stack=base+0x10000;stop=base+0x20000
                def execute(pc,end,*regs):
                    for j,x in [(1,stack),(2,toc),(64,pc),(65,1<<63),(67,stop),*regs]:g.ok(f'P{j:x}={x:016x}')
                    g.ok(f'Z0,{end:x},4');g.cmd('c');assert int(g.cmd('p40'),16)==end,(hex(pc),g.cmd('p40'));g.ok(f'z0,{end:x},4')
                    return int(g.cmd('p3'),16)
                # 763108 setup uses base r28, zero r29, r27=base+13696,
                # r10=1. Break after the last option write, before frame unwind.
                g.write(block,b'\xcc'*64);execute(0x763200,0x7632bc,(28,base),(27,block),(29,0),(10,1))
                settings=g.read(block,64);mode=struct.unpack_from('>I',settings,24)[0]
                assert struct.unpack_from('>I',settings,44)[0]==2
                for n,label in [(-32268,b'Sort Type'),(-32436,b'None'),(-32432,b'Standard'),(-32428,b'Per Emitter With Priorities')]: assert va(word(ui+n),len(label)+1)==label+b'\0'
                print('original default Sort Type: 2, Per Emitter With Priorities')
                assert (settings[0],settings[22],mode,settings[28:31])==(1,1,1,b'\1\1\1')
                cell,flags=word(mtoc-32740),word(mtoc-32736);g.word(cell,base)
                print('constructor real options: enable',settings[0],'enable downsampling',settings[22],'mode',mode,'(1/4 pixels); far/mid/near',tuple(settings[28:31]))
                for label,changed,override,expected in [('default',1,0,(1,47)),('mode 2',2,0,(2,65)),('mode 0',0,0,(0,5)),('adaptive low',3,0,(0,5)),('external veto',1,1,(0,5))]:
                    g.word(block+24,changed);g.write(flags+644,bytes([override]))
                    got=(execute(0x760cd0,stop),execute(0x760d48,stop));assert got==expected
                    print(label,'downsample result, target',got)
                # One concrete producer of the otherwise external +644 veto:
                # screenshot/cubemap helper sets it, keeps the old byte and
                # restores it afterwards. This is not a recorded retail frame.
                shot_toc=word(0xe10860)
                assert word(shot_toc-32768)==flags==0xe9b5f0
                shot_names=word(0xe1085c)
                assert va(word(shot_names-32448),len(b'game/render/screenshot.cpp')+1)==b'game/render/screenshot.cpp\0'
                for a,n in [(shot_toc-32768,32),(0x7a0950,0x28),(0x7a0480,16)]:g.write(a,va(a,n))
                save=base+0x11000
                g.word(block+24,1);g.write(flags+644,b'\x00')
                assert execute(0x760d48,stop)==47
                execute(0x7a0950,0x7a0974,(25,flags),(26,save+0x1000),(29,0),(30,shot_toc),(31,save))
                assert g.read(save+4,1)==b'\0' and g.read(flags+644,1)==b'\1' and execute(0x760d48,stop)==5
                execute(0x7a0480,0x7a048c,(29,flags),(30,shot_toc),(31,save))
                assert g.read(flags+644,1)==b'\0' and execute(0x760d48,stop)==47
                print('original capture override then restore: authored reduced RT47 -> forced full RT5 -> RT47')
                # Execute the actual gate, including the nested feature and resolution
                # readers. Bounds are successors in the retail control-flow graph,
                # before output programming or any external draw.
                self_toc=word(0xe0fe08);debug=word(self_toc-0x7ed8)
                assert debug==0xf7bd6c and flags==word(self_toc-0x7fe4)
                names=word(0xe0fe0c)
                assert word(names-0x7da8)==debug+0x78 and va(word(names-0x7dac),16)==b'Debug Draw Mode\0'
                assert word(names-0x7d9c)==debug+0x5c and va(word(names-0x7da4),16)==b'Debug Technique\0'
                def branch():
                    for j,x in [(1,stack),(2,toc),(64,0x6b444),(65,1<<63),(67,stop),(19,base),(25,debug),(26,flags),(30,self_toc)]:
                        g.ok(f'P{j:x}={x:016x}')
                    ends=(0x6b490,0x6bc08)
                    for end in ends:g.ok(f'Z0,{end:x},4')
                    g.cmd('c');pc=int(g.cmd('p40'),16)
                    for end in ends:g.ok(f'z0,{end:x},4')
                    assert pc in ends,hex(pc)
                    return 5 if pc==ends[0] else int(g.cmd('p3'),16)
                zeros=((debug+0x78,4),(debug+0x5c,4),(flags+0x1dc,4),(flags+644,1))
                for addr,n in zeros:g.write(addr,bytes(n))
                for desc,addr,width,value,want in (
                    ('defaults and neutral outer controls',None,0,0,47),
                    ('Debug Draw Mode',debug+0x78,4,1,5),
                    ('Debug Technique',debug+0x5c,4,1,5),
                    ('render options +0x1dc',flags+0x1dc,4,1,5),
                    ('capture override',flags+644,1,1,5),
                    ('particles disabled',block,1,0,5),
                    ('downsampling disabled',block+22,1,0,5),
                    ('1/16 size',block+24,4,2,65),
                    ('neutral restored',None,0,0,47)):
                    if addr is not None:old=g.read(addr,width);g.write(addr,value.to_bytes(width,'big'))
                    got=branch();assert got==want,(desc,got,want)
                    if addr is not None:g.write(addr,old)
                    print('native world particle gate:',desc,'=> RT',got)
                # Both full and reduced predecessors enter the SAME world-groups
                # scheduler. Observe the real call ABI at 764A64; do not fabricate a
                # per-frame retail submit or execute the downstream RSX stateful path.
                for a,n in [(self_toc-32432,4),(0x6b708,0x60),(0x6bfc4,0x48),(0x760de0,0x20)]:
                    g.write(a,va(a,n))
                alias=word(self_toc-32432); fake_view=base+0x12000
                for selector in (0,1):
                    for enables,want in [(bytes([1,1,1]),[2,1,0]),(bytes([1,0,1]),[2,0])]:
                        tag=0x13572468+selector
                        g.word(fake_view+116,tag);g.write(alias+144,bytes(8))
                        g.write(block+28,enables)
                        for j,x in [(1,stack),(2,toc),(64,0x6b708),(65,1<<63),(67,stop),
                                    (19,base),(27,selector),(29,fake_view),(30,self_toc)]:
                            g.ok(f'P{j:x}={x:016x}')
                        for end in (0x764a64,0x6b764):g.ok(f'Z0,{end:x},4')
                        seen=[]
                        try:
                            for _ in range(4):
                                g.cmd('c');pc=int(g.cmd('p40'),16)
                                if pc==0x6b764:break
                                assert pc==0x764a64 and int(g.cmd('p3'),16)==base
                                seen.append(tuple(int(g.cmd('p'+n),16) for n in ('4','5')))
                                lr=int(g.cmd('p43'),16)
                                assert lr in (0x6c004,0x6bfec,0x6bfd4)
                                g.ok(f'P40={lr:016x}')
                            assert pc==0x6b764
                        finally:
                            for end in (0x764a64,0x6b764):g.ok(f'z0,{end:x},4')
                        assert g.read(alias+144,8)==struct.pack('>2I',tag,tag)
                        assert seen==[(x,selector) for x in want],seen
                        print('native world scheduler group/depth-mode:',seen,'enables',tuple(enables))
                g.write(block+28,settings[28:31])
                # 767DD0 ranks the active 160-byte group placements by world
                # distance. Use its very same comparator OPD and 767808 sorter,
                # not Python's ordering or the raw pool id as priority.
                order_toc=word(0xe10814);cmp_opd=word(order_toc-32368)
                assert word(cmp_opd)==0x760c8c and word(mtoc-32748)==0
                for a,n in [(0x767808,0x5c8),(0x760c8c,0x44),(cmp_opd,8),(mtoc-32748,4),(toc-29988,4)]:g.write(a,va(a,n))
                arr=base+0x40000;arena=base+0x42000;work=base+0x50000
                rows=[(29,9.),(12,100.),(480,4.),(75,49.),(28,2.),(19,15.),(82,37.)]
                g.write(arr,b''.join(struct.pack('>HHf',i,0,d)for i,d in rows))
                g.write(arena,struct.pack('>4I',work,work+0x400,work,0x400))
                execute(0x767808,stop,(3,arr),(4,len(rows)),(5,cmp_opd),(6,arena),(65,1<<63|1<<25|1<<13))
                ranked=[(i,d)for i,_,d in struct.iter_unpack('>HHf',g.read(arr,len(rows)*8))]
                assert ranked==sorted(rows,key=lambda t:t[1]),ranked
                print('original PPU placement sort, nearest -> highest rank:',ranked)


            finally:g.sock.close()
        finally:child.terminate();child.wait(timeout=5)

if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__);ap.add_argument('elf',type=Path);ap.add_argument('--qemu',default=shutil.which('qemu-system-ppc64'));a=ap.parse_args();run(a.elf,a.qemu)
