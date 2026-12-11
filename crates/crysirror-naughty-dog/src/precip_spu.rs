// SPDX-License-Identifier: MPL-2.0
//! Small, bounded local-store execution of the retail precipitation math.
//! No channel, DMA, file or host system interface. Only two math ranges and
//! the original cell-cull kernel are executable. Output transfers use typed
//! boundaries in the host, not original addresses as host pointers.
use anyhow::{Result,bail,ensure};
type Q=[u32;4];
fn bytes(q:Q)->[u8;16]{let mut b=[0;16];for (c,x) in b.chunks_exact_mut(4).zip(q){c.copy_from_slice(&x.to_be_bytes());}b}
fn quad(b:[u8;16])->Q{std::array::from_fn(|i|u32::from_be_bytes(b[i*4..i*4+4].try_into().unwrap()))}
const LS:usize=256*1024;
pub(crate) struct Spu {mem:Box<[u8]>, pub r:[Q;128],pub pc:u32}
impl Spu {
    pub fn from_job(job:&[u8])->Result<Self>{
        // Fix the accepted software revision before evaluating any instructions.
        ensure!(job.len()==0x6bf0&&crate::dc::sid_bytes(job)==0x539d0f24,"unsupported retail precipitation job");
        let mut mem=vec![0;LS].into_boxed_slice();mem[..job.len()].copy_from_slice(job);
        Ok(Self{mem,r:[[0;4];128],pc:0})
    }
    pub fn put(&mut self,a:usize,b:&[u8])->Result<()>{self.mem.get_mut(a..a.checked_add(b.len()).ok_or_else(||anyhow::anyhow!("SPU address"))?).ok_or_else(||anyhow::anyhow!("SPU write outside local store"))?.copy_from_slice(b);Ok(())}
    pub fn data(&self,a:usize,n:usize)->Result<&[u8]>{self.mem.get(a..a.checked_add(n).ok_or_else(||anyhow::anyhow!("SPU address"))?).ok_or_else(|| anyhow::anyhow!("SPU read outside local store"))}
    fn load(&self,a:u32)->Q{let a=a as usize & (LS-16);quad(self.mem[a..a+16].try_into().unwrap())}
    fn store(&mut self,a:u32,q:Q)->Result<()>{let a=a as usize&(LS-16);ensure!(a>=0x6000,"weather write to code {a:x} at {:x} r1={:x} r27={:x} r96={:x} r89={:x}",self.pc-4,self.r[1][0],self.r[27][0],self.r[96][0],self.r[89][0]);self.mem[a..a+16].copy_from_slice(&bytes(q));Ok(())}
    pub fn until(&mut self,stops:&[u32],max:usize)->Result<u32>{
        for _ in 0..max {if stops.contains(&self.pc){return Ok(self.pc)} self.step()?;}bail!("weather job exceeded instruction budget at {:x}",self.pc)
    }
    fn step(&mut self)->Result<()>{
        let pc=self.pc;ensure!(pc%4==0 && ((0x1780..0x21b0).contains(&pc)||(0x25d8..0x267c).contains(&pc)||(0x2808..0x4ad8).contains(&pc)),"weather job PC {pc:#x}");
        let w=u32::from_be_bytes(self.mem[pc as usize..pc as usize+4].try_into().unwrap());self.pc+=4;
        let dst=(w&127)as usize;let a=self.r[((w>>7)&127)as usize];let b=self.r[((w>>14)&127)as usize];let c=self.r[dst];
        let ar=a[0];let br=b[0];let i7=(w>>14)&127;let i10=(((w<<8)as i32)>>22) as u32;let i16=(w>>7)&65535;let rel=pc.wrapping_add_signed((i16 as i16 as i32)*4);
        macro_rules! lanes {($f:expr)=>{std::array::from_fn(|i|($f)(a[i],b[i],c[i]))}}
        let fm=|x|f32::from_bits(x);
        let test=|ok:bool|if ok{u32::MAX}else{0};
        let mut d=dst;
        let q=match w>>28{
            8|11|13|14|15=>{d=((w>>21)&127)as usize;match w>>28{
                8=>lanes!(|x:u32,y:u32,z:u32|(x&!z)|(y&z)),
                11=>{let a=bytes(a);let b=bytes(b);quad(bytes(c).map(|v|match v{0..=127=>if v&16==0{a[(v&15)as usize]}else{b[(v&15)as usize]},128..=191=>0,192..=223=>255,_=>128}))}
                13=>lanes!(|x:u32,y:u32,z:u32|(-fm(x)).mul_add(fm(y),fm(z)).to_bits()),
                14=>lanes!(|x:u32,y:u32,z:u32|fm(x).mul_add(fm(y),fm(z)).to_bits()),
                _=>lanes!(|x:u32,y:u32,z:u32|fm(x).mul_add(fm(y),-fm(z)).to_bits())}}
            _ if w>>25==0x21=>[(w>>7)&0x3ffff;4],
            _ if w>>25==0x09=>return Ok(()), // relative branch hint
            _=>match w>>23{
                0x81=>[(i16 as i16 as i32)as u32;4],0x82=>[i16<<16;4],0xc1=>c.map(|x|x|i16),
                0x67=>self.load(rel),0x47=>{self.store(rel,c)?;return Ok(())},
                0x65=>quad(std::array::from_fn(|i|if i16&(1<<(15-i))!=0{255}else{0})),
                0x46=>{if c[0]&65535!=0{self.pc=rel;}return Ok(())},0x64|0x66|0x40|0x42=>{let op=w>>23; if op==0x64 || op==0x66 ||(op==0x40)==(c[0]==0){self.pc=rel;}if op==0x66{[pc+4,0,0,0]}else{return Ok(())}}
                _=>match w>>24{
                    0x34=>self.load(ar.wrapping_add(i10<<4)),0x24=>{self.store(ar.wrapping_add(i10<<4),c)?;return Ok(())},
                    0x0c=>a.map(|x|i10.wrapping_sub(x)),0x1c=>a.map(|x|x.wrapping_add(i10)),4=>a.map(|x|x|i10),0x14=>a.map(|x|x&i10),
                    0x16=>a.map(|x|x&u32::from_be_bytes([i10 as u8;4])),0x7c=>a.map(|x|test(x==i10)),
                    0x4c=>a.map(|x|test((x as i32)>(i10 as i32))),0x5c=>a.map(|x|test(x>i10)),0x7f=>{ensure!(ar!=i10,"weather kernel halted at {pc:#x}");return Ok(())}
                    _=>match w>>22{
                        0x1da|0x1db=>{let scale=2.0f32.powi(((w>>14)&255) as i32-155);if w>>22==0x1da{a.map(|x|((x as i32 as f32)*scale).to_bits())}else{a.map(|x|((x as f32)*scale).to_bits())}},
                        0x1d8|0x1d9=>{let scale=2.0f32.powi(173-((w>>14)&255) as i32); if w>>22==0x1d8{a.map(|x|(fm(x)*scale)as i32 as u32)}else{a.map(|x|(fm(x)*scale)as u32)}},
                        _=>match w>>21{
                            1|0x201|0x1ac=>return Ok(()),0x1a8=>{self.pc=ar;return Ok(())}
                            0x3ce=>lanes!(|x:u32,y:u32,_|(x>>16)*(y>>16)),0x3c0=>lanes!(|x:u32,y:u32,_|test(x==y)),0xc2=>lanes!(|x:u32,y:u32,_|x.overflowing_add(y).1 as u32),0x340=>lanes!(|x:u32,y:u32,z:u32|x.wrapping_add(y).wrapping_add(z&1)),0xc0=>lanes!(|x:u32,y:u32,_|x.wrapping_add(y)),0x40=>lanes!(|x:u32,y:u32,_|y.wrapping_sub(x)),
                            0x41=>lanes!(|x:u32,y:u32,_|x|y),0xc1=>lanes!(|x:u32,y:u32,_|x&y),0x241=>lanes!(|x:u32,y:u32,_|x^y),0x2c1=>lanes!(|x:u32,y:u32,_|x&!y),
                            0x2c4=>lanes!(|x:u32,y:u32,_|(fm(x)+fm(y)).to_bits()),0x2c5=>lanes!(|x:u32,y:u32,_|(fm(x)-fm(y)).to_bits()),0x2c6=>lanes!(|x:u32,y:u32,_|(fm(x)*fm(y)).to_bits()),
                            0x2ca=>lanes!(|x:u32,y:u32,_|test(fm(x).abs()>fm(y).abs())),0x2c2=>lanes!(|x:u32,y:u32,_|test(fm(x)>fm(y))),
                            0x2c0=>lanes!(|x:u32,y:u32,_|test(x>y)),0x240=>lanes!(|x:u32,y:u32,_|test((x as i32)>(y as i32))),
                            0x2a5=>a.map(u32::leading_zeros),0x79=>a.map(|x|x.checked_shr(i7.wrapping_neg()&63).unwrap_or(0)),
                            0x7b=>a.map(|x|x.checked_shl(i7&63).unwrap_or(0)),0x5b=>lanes!(|x:u32,y:u32,_|x.checked_shl(y&63).unwrap_or(0)),
                            0x1fc=>{let mut v=bytes(a);v.rotate_left(i7 as usize&15);quad(v)},
                            0x1dc=>{let mut v=bytes(a);v.rotate_left(br as usize&15);quad(v)},
                            0x1f9=>quad((u128::from_be_bytes(bytes(a))>>(i7.wrapping_neg()&7)).to_be_bytes()),
                            0x1ff=>quad(u128::from_be_bytes(bytes(a)).checked_shl(8*(i7&31)).unwrap_or(0).to_be_bytes()),
                            0x1f4..=0x1f6=>{let n=1usize<<((w>>21)-0x1f4);let p=(ar.wrapping_add(i7) as usize)&(16-n);let mut z=std::array::from_fn(|i|16+i as u8);for j in 0..n{z[p+j]=(4-n+j)as u8;}quad(z)},
                            0x3c5=>lanes!(|x:u32,y:u32,_|(x&0xffff0000).wrapping_mul(y&65535)),0x3cc=>lanes!(|x:u32,y:u32,_|(x&65535)*(y&65535)),
                            0x1c4=>self.load(ar.wrapping_add(br)),0x144=>{self.store(ar.wrapping_add(br),c)?;return Ok(())}
                            0x1b8=>a.map(|x|fm(x).recip().to_bits()),0x1b9=>a.map(|x|fm(x).abs().sqrt().recip().to_bits()),0x3d4=>b,
                            0x1b0=>[a.iter().enumerate().fold(0u32,|s,(i,w)|s|((w&1)<<(3-i))),0,0,0],
                            _=>bail!("unsupported weather math at {pc:#x}: {w:08x}"),
                        }
                    }
                }
            }
        };self.r[d]=q;Ok(())
    }
}

/// The shipped controller writes a 1008-byte big-endian input block. Run
/// the two private compute entry points over local-store memory; only the
/// deferred cell and packed-vertex transfer boundaries are handled here.
pub(crate) fn geometry(job:&[u8],curves:&[[f32;3];96],packet:&[u8;1008],view_projection:glam::Mat4)->Result<Vec<[u8;32]>>{
    const CTX:usize=0xc000;const DESC:usize=0xc100;const PARAM:usize=0xc200;
    const CELLS:usize=0xd000;const OUT:usize=0x18000;const STOP:u32=0x3fff0;
    let mut m=Spu::from_job(job)?;
    for i in 0..97{let p=curves[i%96];m.put(0xa5b0+i*16,&bytes([p[0].to_bits(),p[1].to_bits(),p[2].to_bits(),0]))?;}
    let pack=|m:&mut Spu,o:usize,v:usize|m.put(o,&(v as u32).to_be_bytes());
    m.put(PARAM,packet)?;
    // Stage 1 loads ctx[2] (0x18ec), then six distinct normalized
    // world-space frustum planes at +16..96 (0x1efc..0x203c).
    // It rejects cells only if the smallest plane distance + radius < 0.
    // Do not leave this DMA pointing into the executable's text at LS zero.
    const CAMERA:usize=0xc700;
    // This is a separate pointer (CTX+8). PARAM+256 is an affine camera
    // transform for flake motion, NOT the view-projection for frustum culling.
    let [x,y,z,w]=view_projection.transpose().to_cols_array_2d().map(glam::Vec4::from_array);
    for(i,p)in [w+x,w-x,w+y,w-y,z,w-z].into_iter().enumerate(){
        let len=p.truncate().length();let p=if len>1e-8{p/len}else{glam::Vec4::W};
        m.put(CAMERA+16+i*16,&bytes(p.to_array().map(f32::to_bits)))?;
    }
    for (o,v)in [(0,DESC),(4,PARAM),(8,CAMERA),(76,CELLS),(92,CELLS),(104,64*1024),(152,0)]{pack(&mut m,CTX+o,v)?;}
    let init=|m:&mut Spu,pc|{m.r=[[0;4];128];m.r[0]=[STOP,0,0,0];m.r[1]=[0x3d000,0,0,0];m.r[3]=[CTX as u32,0,0,0];m.pc=pc;};
    init(&mut m,0x1780);
    let mut cells=Vec::new();
    loop{
        let pc=m.until(&[0x12d0,STOP],8_000_000)?;
        if pc==STOP{break}
        let n=m.r[4][0] as usize;ensure!(n<=1000 && cells.len()+n<=12000,"weather cell budget: {n}");
        for c in m.data(CELLS,48*n)?.chunks_exact(48){cells.push(<[u8;48]>::try_from(c)?);}
        m.pc=m.r[0][0];
    }
    let q=u32::from_be_bytes(packet[976..980].try_into()?)as usize;
    ensure!((1..=128).contains(&q)&&cells.len()*q<=100_000,"weather quad budget cells={} q={q}",cells.len());
    let kind=u32::from_be_bytes(packet[4..8].try_into()?);
    ensure!(kind<=1,"unsupported precipitation geometry kind {kind}");
    let mut result=Vec::new();
    for chunk in cells.chunks((1024/q).max(1)){
        for (i,b) in chunk.iter().enumerate(){m.put(CELLS+i*48,b)?;}
        for(o,v)in [(176,CELLS),(72,OUT),(88,OUT),(76,OUT),(92,OUT),(104,64*1024),(152,0)]{pack(&mut m,CTX+o,v)?;}
        pack(&mut m,DESC+24,chunk.len())?;
        init(&mut m,if kind==0{0x3b78}else{0x2cf8});
        let pc=m.until(&[0x21b0,STOP],15_000_000)?;
        if pc==STOP{continue}
        let n=m.r[5][0]as usize;
        ensure!(n==q*chunk.len()&&m.r[4][0]as usize==n*4,"weather vertex transfer: {n} quads from {} cells",chunk.len());
        for b in m.data(OUT,32*n)?.chunks_exact(32){result.push(<[u8;32]>::try_from(b)?);}
    }
    Ok(result)
}
