"""Evaluate the narrow subset of RSX fragment instructions used by the BCAS20097
fog and tanker material controls. Unknown operations or unverified predication
raise instead of silently approximating. Not a general graphics emulator."""
import struct,math
def execute(p,f,patches,vals,tex,inputs,physical=True):
    u=p.u32
    rs=[[[0.]*4 for i in range(64)] for j in range(2)]
    backing=[[0]*4 for _ in range(64)]
    def read_reg(h,r,j):
        if not physical:return rs[h][r][j]
        if not h:return struct.unpack(">f",backing[r][j].to_bytes(4,"big"))[0]
        w=backing[r//2][(r%2)*2+j//2]
        return struct.unpack(">e",((w>>(16*(j%2)))&65535).to_bytes(2,"big"))[0]
    def write_reg(h,r,j,v):
        rs[h][r][j]=v
        if not physical:return
        if not h:backing[r][j]=int.from_bytes(struct.pack(">f",v),"big");return
        side=(r%2)*2+j//2;sh=16*(j%2);raw=int.from_bytes(struct.pack(">e",v),"big")<<sh
        backing[r//2][side]=(backing[r//2][side]&~(65535<<sh))|raw
    cc=[0.]*4
    def half(v):return struct.unpack('>e',struct.pack('>e',v))[0]
    def single(v):return struct.unpack('>f',struct.pack('>f',v))[0]
    def wr(i):v=u(i);return(v<<16&0xffffffff)|(v>>16)
    def vec(op,*args):return [op(*v) for v in zip(*args)]
    pc=0;n=0;skip=None;branch=None
    while pc<u(f):
        if skip is not None and pc==skip[0]:pc=skip[1];skip=None
        at=pc;dst,*reg=[wr(f+u(f+16)+pc+4*k)for k in range(4)]; pc+=16
        if (dst>>24&63)==2 and reg[1]>>31:
            # Native IF pred GT.cc.x; branch targets are in four-byte words.
            assert at==0x140 and (reg[0]>>18&7)==4
            els=4*(reg[1]&0x7fffffff);end=4*reg[2]
            assert (els,end)==(0x330,0x590)
            if cc[0]>0:skip=(els,end);branch='geometry'
            else:pc=els;branch='far'
            n+=1;continue
        c=None
        if any(v&3==2 for v in reg):
            c=vals[patches[pc]] if pc in patches else [struct.unpack('>f',wr(f+u(f+16)+pc+4*k).to_bytes(4,'big'))[0]for k in range(4)]
            pc+=16
        def src(k):
            w=reg[k];typ=w&3
            q=[read_reg(w>>8&1,w>>2&63,j)for j in range(4)] if typ==0 else inputs[dst>>13&15] if typ==1 else c
            assert q is not None
            z=[q[w>>(9+2*j)&3]for j in range(4)]
            if (k==0 and w>>29&1)or(k!=0 and w>>18&1):z=list(map(abs,z))
            return [-x for x in z] if w>>17&1 else z
        op=(dst>>24)&63;a=src(0)
        if op==0x3d:
            assert dst&(1<<30)
            n+=1;continue # scheduling fence, no destination register
        if op==1:out=a
        elif op==2:out=vec(lambda x,y:x*y,a,src(1))
        elif op==3:out=vec(lambda x,y:x+y,a,src(1))
        elif op==4:out=vec(lambda x,y,z:x*y+z,a,src(1),src(2))
        elif op==5:out=[sum(x*y for x,y in zip(a[:3],src(1)[:3]))]*4
        elif op==6:out=[sum(x*y for x,y in zip(a,src(1)))]*4
        elif op==10:out=vec(lambda x,y:float(x<y),a,src(1))
        elif op==0x1a:out=[1./a[0]]*4
        elif op==8:out=vec(min,a,src(1))
        elif op==9:out=vec(max,a,src(1))
        elif op==0x11:out=list(map(math.floor,a))
        elif op in(0x17,0x2f):
            unit=dst>>17&15;out=tex[unit](a,src(1)) if callable(tex[unit]) else tex[unit]
        elif op==0x1b:out=[1./math.sqrt(abs(a[0]))]*4
        elif op==0x1c:out=[2**a[0]]*4
        elif op==0x1d:out=[math.log2(abs(a[0]))]*4
        elif op==0x39:
            length=math.sqrt(sum(v*v for v in a[:3]));out=[v/length for v in a[:3]]+[0.]
            assert not dst>>(9+3)&1 # the tested program only writes xyz
        elif op==0x3b:
            den=math.sqrt(abs(src(1)[0]));out=[0. if x==0. else x/den for x in a]
        elif op==0x3a:out=[v/src(1)[0]for v in a]
        else:raise ValueError(f'unexpected {at:x} {op:x}')
        assert reg[1]>>28&7==0
        if dst>>31:out=[min(1.,max(0.,v))for v in out]
        out=list(map(half if dst>>7&1 or (dst>>22&3)==1 else single,out))
        for j in range(4):
            if not dst>>(9+j)&1:continue
            pred=reg[0]>>18&7;select=cc[reg[0]>>(21+2*j)&3]
            assert pred in(5,7)
            if pred==5 and not select:continue
            write_reg(dst>>7&1,dst>>1&63,j,out[j])
            if dst>>8&1:cc[j]=out[j]
        n+=1
        if dst&1:break
    assert pc==u(f)
    return branch,[read_reg(1,0,j)for j in range(4)]
