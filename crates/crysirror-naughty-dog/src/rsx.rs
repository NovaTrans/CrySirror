// SPDX-License-Identifier: MPL-2.0
//! RSX fragment programs of `MATERIAL_TABLE_1` shaders: instruction decode
//! and the recognition of material layering the programs compute.
//!
//! A shader entry is 16 bytes `{?, ?, vertex program, fragment program}`
//! from table +0x1c (count at +8); a pass's data word 0 holds the shader
//! index in its high half. A fragment program stores its microcode length at +0
//! and the microcode offset at +0x10. Instruction words are big-endian with
//! their 16-bit halves swapped; word 0 holds the opcode (bits 24–29),
//! destination (1–6, half precision bit 7), write mask (9–12), input
//! (13–16), texture unit (17–20), saturation (31) and end (0); words 1–3
//! the sources (type bits 0–1: temporary, input or constant; index 2–7,
//! half 8, swizzle 9–16, negate 17). An instruction with a constant source
//! is followed by the 16-byte constant.
use crate::mesh::Loaded;
use anyhow::{Context, Result, ensure};

pub const MOV: u8 = 0x01;
pub const MUL: u8 = 0x02;
pub const ADD: u8 = 0x03;
pub const MAD: u8 = 0x04;
pub const TEX: u8 = 0x17;
pub const NRM: u8 = 0x39;
pub const DIV: u8 = 0x3a;

/// Fragment inputs by index (`TEX2` is 6).
pub const INPUTS: [&str; 16] = ["WPOS", "COL0", "COL1", "FOGC", "TEX0", "TEX1", "TEX2", "TEX3", "TEX4", "TEX5", "TEX6", "TEX7", "TEX8", "TEX9", "SSA", "FACE"];
const INPUT_TEX2: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Operand {
    /// Temporary register (`H` half or `R` full precision).
    Temp { half: bool, index: u8 },
    Input(u8),
    /// The instruction's constant.
    Const,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub operand: Operand,
    pub swizzle: [u8; 4],
    pub negate: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    pub op: u8,
    pub saturate: bool,
    pub half: bool,
    pub dst: u8,
    pub mask: [bool; 4],
    pub texture: u8,
    pub sources: [Source; 3],
    pub constant: Option<[f32; 4]>,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let w = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?);
    Some(w.rotate_left(16))
}

/// Decode microcode until the end bit (at most `bytes.len()`).
pub fn decode(bytes: &[u8]) -> Vec<Instruction> {
    let mut out = Vec::new();
    let mut at = 0;
    while let (Some(w0), Some(w1), Some(w2), Some(w3)) = (word(bytes, at), word(bytes, at + 4), word(bytes, at + 8), word(bytes, at + 12)) {
        at += 16;
        let input = ((w0 >> 13) & 0xf) as u8;
        let source = |w: u32| Source {
            operand: match w & 3 {
                0 => Operand::Temp { half: (w >> 8) & 1 != 0, index: ((w >> 2) & 0x3f) as u8 },
                1 => Operand::Input(input),
                _ => Operand::Const,
            },
            swizzle: std::array::from_fn(|k| ((w >> (9 + 2 * k)) & 3) as u8),
            negate: (w >> 17) & 1 != 0,
        };
        let sources = [source(w1), source(w2), source(w3)];
        let constant = if sources.iter().any(|s| s.operand == Operand::Const) {
            let c: Option<Vec<f32>> = (0..4).map(|k| word(bytes, at + 4 * k).map(f32::from_bits)).collect();
            at += 16;
            c.map(|c| [c[0], c[1], c[2], c[3]])
        } else {
            None
        };
        out.push(Instruction {
            op: ((w0 >> 24) & 0x3f) as u8,
            saturate: (w0 >> 31) & 1 != 0,
            half: (w0 >> 7) & 1 != 0,
            dst: ((w0 >> 1) & 0x3f) as u8,
            mask: std::array::from_fn(|k| (w0 >> (9 + k)) & 1 != 0),
            texture: ((w0 >> 17) & 0xf) as u8,
            sources,
            constant,
        });
        if w0 & 1 != 0 {
            break;
        }
    }
    out
}

/// The fragment program of pass data `data` (`MATERIAL_TABLE_1` shader).
pub fn pass_program(p: &Loaded, data: usize) -> Result<Vec<Instruction>> {
    shader_program(p, (p.u32(data)? >> 16) as usize)
}

/// Original cheap wall paint permutation. Slots 6/8/9 patch the two color
/// coefficients and the two UV divisors. Fingerprint the source modifiers
/// as well: both uses of (w-1) in MAD are ABS (not negative paint).
pub(crate) fn paint_mix_program(p:&Loaded,data:usize)->Result<bool>{
    let t=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("material table")?.payload_offset as usize;
    let ix=(p.u32(data)?>>16)as usize;
    if ix>=p.u32(t+8)? as usize{return Ok(false)}
    let f=p.ptr(p.ptr(t+28)?+ix*16+12)?;
    if p.u32(f)?!=0x400||p.u32(f+20)?!=10{return Ok(false)}
    let code=f+p.u32(f+16)? as usize;
    for (at,w) in [(0x50,0x3a001006),(0xa0,0x02000600),(0xf0,0x17000480),
                   (0x270,0x04400e80),(0x274,0x3c9dff10),(0x278,0x0003c802),
                   (0x27c,0x0005ff10),(0x290,0x03400e8e),(0x300,0x02400e80)]{
        if p.u32(code+at)?.rotate_left(16)!=w{return Ok(false)}
    }
    for (k,slots) in [(6,&[0x2au16,0x28][..]),(8,&[4][..]),(9,&[6][..])]{
        let a=f+p.u32(f+24+k*4)? as usize;
        if p.u16(a)? as usize!=slots.len(){return Ok(false)}
        for (i,s) in slots.iter().enumerate(){if p.u16(a+2+i*2)?!=*s{return Ok(false)}}
    }
    Ok(true)
}
/// Single stone albedo with authored, independently tinted second lobe.
pub(crate) fn paint_column_layers(p:&Loaded,data:usize)->Result<Option<LayerBlend>>{
    let t=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("material table")?.payload_offset as usize;
    let ix=(p.u32(data)?>>16)as usize;if ix>=p.u32(t+8)? as usize{return Ok(None)}
    let f=p.ptr(p.ptr(t+28)?+ix*16+12)?;
    if p.u32(f)?!=0x420||p.u32(f+20)?!=10{return Ok(None)}
    let code=f+p.u32(f+16)? as usize;
    for (at,w) in [(0x110,0x1700048c),(0x230,0x17068e82),(0x240,0x02400e82),
        (0x270,0x04400e88),(0x274,0x3c9dff04),(0x27c,0x0005ff04),
        (0x2b0,0x17048e88),(0x2c0,0x03400e88),(0x2d0,0x04400e82),(0x2e0,0x02400e82)]{
        if p.u32(code+at)?.rotate_left(16)!=w{return Ok(None)}
    }
    for(k,slots)in [(6,&[0x25u16][..]),(7,&[0x2a,0x28][..]),(8,&[0xc,5][..]),(9,&[8][..])]{
        let a=f+p.u32(f+24+k*4)? as usize;if p.u16(a)? as usize!=slots.len(){return Ok(None)}
        for(i,s)in slots.iter().enumerate(){if p.u16(a+2+i*2)?!=*s{return Ok(None)}}
    }
    let table=p.ptr(data+20)?;let n=(p.u32(data+8)?&0xffff)as usize;ensure!(n<=256,"material binding count");
    let mut id=[None;4];let count=p.u16(data+12)? as u32;
    for i in 0..n{let r=table+16*i;if p.u32(r+4)?&0xffff!=0x202{continue}
        let unit=(p.u32(r)?>>16)as usize;let slot=p.u32(r+12)?;
        if unit<4 && slot<count{id[unit]=Some(slot as u8)}
    }
    Ok(match(id[2],id[3],id[0]){(Some(side),Some(top),Some(mask))=>Some(LayerBlend{
        side,top:Top::Sampler(top),weight:Weight::Mask{sampler:mask,softness:0.1}
    }),_=>None})
}
/// Authored transparent color pass: RSX alpha blend pair and exact fragment opacity/cube inputs.
pub(crate) fn window_glass_slots(p:&Loaded,data:usize)->Result<Option<([usize;4],bool)>>{
    let t=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("material table")?.payload_offset as usize;
    let ix=(p.u32(data)?>>16)as usize;if ix>=p.u32(t+8)? as usize{return Ok(None)}
    // GCM FUNC_ADD, SRC_ALPHA and ONE_MINUS_SRC_ALPHA in both lanes.
    if p.u16(data+0x20)?!=0x7380 || p.u32(data+0x2c)?!=0x80068006 ||
        p.u32(data+0x30)?!=0x03020303 || p.u32(data+0x34)?!=0x03020303{return Ok(None)}
    let f=p.ptr(p.ptr(t+28)?+ix*16+12)?;let k=f+p.u32(f+16)? as usize;
    let (key,mask,add,sat)=match(p.u32(f)?,p.u32(f+20)?){
        (0x4a0,10)=>(false,0x1f0,0x460,0x470),(0x7a0,22)=>(true,0x730,0x750,0x790),_=>return Ok(None)};
    let op=|at:usize|->Result<u32>{Ok(p.u32(k+at)?.rotate_left(16))};
    if op(mask)?>>24!=0x17 || op(mask)?>>17&15!=0 || op(add)?>>24!=3 ||
        op(sat)? & 0xff001f80 != 0x83001080 {return Ok(None)}
    let tab=p.ptr(data+20)?;let n=(p.u32(data+8)?&65535)as usize;
    let count=usize::from(p.u16(data+12)?);ensure!(n<=256,"glass bindings");
    let mut slots=[None;5];let mut ambient=false;
    for i in 0..n{let at=tab+16*i;let unit=(p.u32(at)?>>16)as usize;
        match(p.u32(at+4)?&65535,unit){
            (0x202,0|1|2|4)=>{let slot=p.u32(at+12)? as usize;if slot<count{slots[unit]=Some(slot)}}
            (0x201,3)=>{let s=p.ptr(at+8)?;ambient=p.data.get(s..).is_some_and(|b|b.starts_with(b"AmbientColorSampler\0"));}, _=>{}
        }
    }
    Ok(match(slots,ambient){([Some(mask),Some(normal),Some(color),_,Some(cube)],true)=>Some(([mask,normal,color,cube],key)),_=>None})
}
/// Opaque placed-light reflection permutation: match the original terminal
/// combination of diffuse, masked cubemap and two masked Blinn lobes, not a
/// material name or a shader table index (those vary by package).
pub(crate) fn baked_cube_blinn_slots(p:&Loaded,data:usize)->Result<Option<[usize;3]>> {
    let table=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("material table")?.payload_offset as usize;
    let ix=(p.u32(data)?>>16) as usize;
    if ix>=p.u32(table+8)? as usize || p.u16(data+32)?!=0x7980 { return Ok(None); }
    let fp=p.ptr(p.ptr(table+28)?+16*ix+12)?;
    if p.u32(fp)?!=0x4b0 || p.u32(fp+20)?!=9 { return Ok(None); }
    let code=fp+p.u32(fp+16)? as usize;
    for (at,value) in [(0x0c0,0x05400882),(0x0e0,0x04400e84),(0x290,0x17040e84),
            (0x2e0,0x17068482),(0x320,0x04400e84),(0x410,0x04400e80),(0x420,0x04400e80)] {
        if p.u32(code+at)?.rotate_left(16)!=value {return Ok(None);}
    }
    let tab=p.ptr(data+20)?;let n=usize::from(p.u16(data+10)?);
    ensure!(n<=256,"cube material bindings");let mut slots=[None;3];let mut found=0;
    for idx in 0..n { let at=tab+16*idx;let unit=p.u32(at)?>>16;let kind=p.u16(at+6)?;
        if kind==0x202 && (1..=3).contains(&unit) {
            let s=p.u32(at+12)? as usize;if s<usize::from(p.u16(data+12)?){slots[unit as usize-1]=Some(s);}
        } else if kind==0x201 && (unit==0 || unit==13) {
            let addr=p.ptr(at+8)?;let name=p.data.get(addr..).and_then(|b|b.split(|x|*x==0).next()).unwrap_or_default();
            found|=match (unit,name){(0,b"AmbientOcclusionSampler")=>1,(13,b"FullScreenDiffuseLightSampler")=>2,_=>0};
        }
    }
    Ok(match (slots,found) {([Some(albedo),Some(cube),Some(mask)],3)=>Some([albedo,cube,mask]),_=>None})
}
/// A foreground local-light resolve: diffuse.rgb from the native material's
/// light prepass is *added to incident light then multiplied by albedo*.
/// Match the complete producer/consumer binding and the arithmetic links,
/// not the car art path, pass shader index, or the presence of a light sampler.
pub(crate) fn screen_local_diffuse(p:&Loaded,data:usize)->Result<bool>{
    if p.u16(data+32)?!=0x7980{return Ok(false)}
    let t=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("material table")?.payload_offset as usize;
    let ix=(p.u32(data)?>>16)as usize;if ix>=p.u32(t+8)?as usize{return Ok(false)}
    let f=p.ptr(p.ptr(t+28)?+16*ix+12)?;
    if p.u32(f)?!=0x4a0 || p.u32(f+20)?!=8{return Ok(false)}
    let pc=f+p.u32(f+16)? as usize;
    for (o,v) in [(0x0150,0x171c0e06),(0x0190,0x171a1e06),
        (0x0360,0x03400e8a),(0x0364,0x1c9dc80c),(0x0368,0x0001c908),
        (0x0390,0x17028e84),(0x03a0,0x02400e84),(0x03a4,0x1c9dc908),
        (0x03a8,0x0001c914),(0x0410,0x04400e80)] {
        if p.u32(pc+o)?.rotate_left(16)!=v{return Ok(false)}
    }
    let count=usize::from(p.u16(data+10)?);ensure!(count<=256,"local screen light bindings");
    let tb=p.ptr(data+20)?;let mut seen=0;
    for k in 0..count{let a=tb+16*k;if p.u16(a+6)?!=0x201{continue}
        let q=p.ptr(a+8)?;let name=p.data.get(q..).and_then(|b|b.split(|c|*c==0).next()).unwrap_or_default();
        seen|=match(p.u16(a)?,name){(12,b"WorldNormalMapSampler")=>1,(13,b"FullScreenDiffuseLightSampler")=>2,(14,b"FullScreenSpecularLightSampler")=>4,_=>0};
    }
    Ok(seen==7)
}
/// This particular packed-normal producer outputs a three-column TBN and
/// gloss exponent 8. Fingerprint *both* programs, not per-package shader
/// indices or texture names. Other encountered programs take the old path.
pub(crate) fn local_normal_producer(p:&Loaded,pass:usize)->Result<Option<[u32;2]>>{
    if p.u32(pass+8)?!=3 {return Ok(None)}
    let data=p.ptr(pass+16)?;
    if p.u16(data+32)?!=0xf980 {return Ok(None)}
    let table=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("material table")?.payload_offset as usize;
    let idx=(p.u32(data)?>>16) as usize;if idx>=p.u32(table+8)? as usize{return Ok(None)}
    let d=p.ptr(table+28)?+16*idx;let v=p.ptr(d+8)?;let f=p.ptr(d+12)?;
    if p.u16(v)?!=31 || p.u32(f)?!=0x1d0{return Ok(None)}
    // Embedded constants are included: other exponents cannot silently be
    // treated as 8 (FP41 +0xe0). Both external sampler IDs are resolved below.
    for (pr,len,h) in [(v,496,0x5cde4ed2eddb72fdu64),(f,464,0x48aa048830bbb711)] {
        let a=pr+p.u32(pr+16)? as usize;
        let bytes=p.data.get(a..a+len).context("truncated normal producer")?;
        if bytes.iter().fold(0xcbf29ce484222325u64,|s,&x|(s^u64::from(x)).wrapping_mul(0x100000001b3))!=h{return Ok(None)}
    }
    let n=usize::from(p.u16(data+10)?);ensure!(n<=256,"normal-prepass bindings");
    let t=p.ptr(data+20)?;let samplers=p.ptr(data+24)?;let mut ids=[None;2];
    for j in 0..n {let a=t+16*j;let unit=p.u16(a)? as usize;
        if unit<2 && p.u16(a+6)?==0x202 {let slot=p.u32(a+12)? as usize;
            ensure!(slot<usize::from(p.u16(data+12)?),"normal-prepass sampler index");
            ids[unit]=Some(p.u32(p.ptr(samplers+16*slot)?)?);}
    }
    Ok(match ids{[Some(coverage),Some(normal)]=>Some([normal,coverage]),_=>None})
}
/// Opaque angular cover that resolves screen-space diffuse without a local
/// specular target. T13 is consumed in a full RGB add to sky + sunlight;
/// that sum is multiplied by the computed slope/sheen albedo.
pub(crate) fn angular_local_diffuse(p:&Loaded,data:usize)->Result<bool>{
    if p.u16(data+32)?!=0x7980{return Ok(false)}
    let t=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("material table")?.payload_offset as usize;
    let ix=(p.u32(data)?>>16)as usize;if ix>=p.u32(t+8)?as usize{return Ok(false)}
    let f=p.ptr(p.ptr(t+28)?+ix*16+12)?;
    if p.u32(f)?!=0x560||p.u32(f+20)?!=13{return Ok(false)}
    let pc=f+p.u32(f+16)? as usize;
    for(o,v)in[(0x0180,0x171a1e00),(0x0430,0x17028e84),(0x04a0,0x03400e84),
        (0x04b0,0x04400e84),(0x04c0,0x03400e80),(0x04c4,0x1c9dc910),(0x04c8,0x0001c800),
        (0x04d0,0x02400e80),(0x04d4,0x1c9dc908),(0x04d8,0x0001c900)]{
        if p.u32(pc+o)?.rotate_left(16)!=v{return Ok(false)}
    }
    let n=usize::from(p.u16(data+10)?);ensure!(n<=256,"slope light sampler count");let list=p.ptr(data+20)?;let mut seen=0;
    for i in 0..n{let a=list+16*i;if p.u16(a+6)?!=0x201{continue}
        let at=p.ptr(a+8)?;let s=p.data.get(at..).and_then(|b|b.split(|v|*v==0).next()).unwrap_or_default();
        seen|=match (p.u16(a)?,s){(12,b"WorldNormalMapSampler")=>1,(13,b"FullScreenDiffuseLightSampler")=>2,
            (0,b"AmbientOcclusionSampler")=>4,(14,_)=>8,_=>0};
    }
    Ok(seen==7)
}
/// One foreground diffuse-light/normal-driven ambient cube resolve. Recognize
/// the native operations and symbolic sources, not art or shader indices.
pub(crate) fn directional_probe_blinn(p:&Loaded,data:usize)->Result<bool>{
    let t=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("material table")?.payload_offset as usize;
    let ix=(p.u32(data)?>>16)as usize;if ix>=p.u32(t+8)? as usize{return Ok(false)}
    let f=p.ptr(p.ptr(t+28)?+ix*16+12)?;
    if p.u32(f)?!=0x430||p.u32(f+20)?!=8{return Ok(false)}
    let code=f+p.u32(f+16)? as usize;
    for(at,w)in [(0x1e0,0x17040e82),(0x1f0,0x02000e82),(0x2c0,0x04400e88),
        (0x330,0x17028e82),(0x340,0x02400e88),(0x3a0,0x04400e80),(0x3a8,0x104)]{
        if p.u32(code+at)?.rotate_left(16)!=w{return Ok(false)}
    }
    let tab=p.ptr(data+20)?;let n=(p.u32(data+8)?&65535)as usize;ensure!(n<=256,"lighting bindings");
    let mut seen=0;
    for i in 0..n{let a=tab+16*i;if p.u32(a+4)?&65535!=0x201{continue}
        let Ok(s)=p.ptr(a+8)else{continue};let name=p.data.get(s..).and_then(|b|b.split(|v|*v==0).next()).unwrap_or_default();
        seen|=match (p.u32(a)?>>16,name){(2,b"AmbientColorSampler")=>1,(0,b"AmbientOcclusionSampler")=>2,
            (13,b"FullScreenDiffuseLightSampler")=>4,(12,b"WorldNormalMapSampler")=>8,_=>0};
    }Ok(seen==15)
}
/// Diffuse-only foreground resolve. Match both the fragment program and the
/// vertex stream that writes pow(v4.y, 2.2) to TEX5.y. The other foreground
/// variants can have entirely different vertex occlusion and gloss rules.
pub(crate) fn foreground_diffuse(p: &Loaded, data: usize) -> Result<Option<usize>> {
    let Some(t) = p.directory.items.iter().find(|i| i.kind == "MATERIAL_TABLE_1") else { return Ok(None) };
    let t = t.payload_offset as usize;
    let ix = (p.u32(data)? >> 16) as usize;
    if ix >= p.u32(t+8)? as usize { return Ok(None) }
    let record = p.ptr(t+28)? + 16*ix;
    let f = p.ptr(record+12)?;
    let vp = p.ptr(record+8)?;
    if p.u32(f)? != 0x2d0 || p.u32(f+20)? != 8 || p.u16(vp)? != 40 { return Ok(None) }
    let c = f + p.u32(f+16)? as usize;
    for (offset, word) in [(0x20,0x01412280),(0x30,0x04400e80),(0x160,0x17040e80),
        (0x170,0x02000e82),(0x190,0x17000280),(0x1a0,0x02400e80),(0x1b0,0x171a1000),
        (0x1d0,0x02400e80),(0x200,0x17028e82),(0x230,0x04400e80),(0x240,0x02400e80)] {
        if p.u32(c+offset)?.rotate_left(16) != word { return Ok(None) }
    }
    let v = vp + p.u32(vp+16)? as usize;
    if p.u32(vp+24)? != 466 || p.f32(vp+36)? != 2.2 ||
        p.u32(v+16*6+4)? != 0x6800040d || p.u32(v+16*15+4)? != 0x009d207f ||
        p.u32(v+16*20+4)? != 0x7040000d || p.u32(v+16*23+12)? != 0x60409fb0 { return Ok(None) }
    let n = usize::from(p.u16(data+10)?); ensure!(n <= 256, "foreground bindings");
    let (mut seen, mut albedo) = (0, None);
    let bindings = p.ptr(data+20)?;
    for j in 0..n {
        let a = bindings + 16*j;
        let unit = p.u32(a)? >> 16;
        match (p.u16(a+6)?, unit) {
            (0x201, 0|2|13) => {
                let s = p.ptr(a+8)?;
                let label = p.data.get(s..).and_then(|b|b.split(|c|*c == 0).next()).unwrap_or_default();
                seen |= match (unit, label) {
                    (0,b"AmbientOcclusionSampler")=>1, (2,b"AmbientColorSampler")=>2,
                    (13,b"FullScreenDiffuseLightSampler")=>4, _=>0
                };
            }
            (0x202, 1) => { let slot = p.u32(a+12)? as usize; if slot < usize::from(p.u16(data+12)?) { albedo=Some(slot); } }
            _ => {}
        }
    }
    Ok(albedo.filter(|_| seen==7))
}
/// Two-sided diffuse resolve. Recognize the SHA-independent FP instruction
/// sequence, author constant patch at 0x1b0 and the actual screen samplers.
/// Other equally named plant materials use different lighting programs.
pub(crate) fn baked_transmission_program(p:&Loaded,data:usize)->Result<bool>{
    let Some(t)=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1") else{return Ok(false)};
    let t=t.payload_offset as usize;
    let ix=(p.u32(data)?>>16)as usize;if ix>=p.u32(t+8)? as usize{return Ok(false)}
    let f=p.ptr(p.ptr(t+28)?+ix*16+12)?;if p.u32(f)?!=0x270 || p.u32(f+20)?!=7{return Ok(false)}
    let c=f+p.u32(f+16)? as usize;
    for (at,w) in [(0xb0,0x85400484),(0x140,0x17028e86),(0x180,0x8101d000),(0x184,0x1c9e0001),(0x190,0x04400e8a),(0x1a0,0x02000e80),(0x1c0,0x02400e88),(0x1d0,0x04000e80),(0x1e0,0x02400e80)] {
        if p.u32(c+at)?.rotate_left(16)!=w {return Ok(false)}
    }
    let patch=f+p.u32(f+24+24)? as usize;if p.u16(patch)?!=1 || p.u16(patch+2)?!=27{return Ok(false)}
    let tab=p.ptr(data+20)?;let n=usize::from(p.u16(data+10)?);ensure!(n<=256,"transmission bindings");
    let mut seen=0;
    for i in 0..n{let a=tab+i*16;if p.u16(a+6)?!=0x201{continue}
        let Ok(k)=p.ptr(a+8)else{continue};let name=p.data.get(k..).and_then(|b|b.split(|v|*v==0).next()).unwrap_or_default();
        seen|=match(p.u32(a)?>>16,name){(13,b"FullScreenDiffuseLightSampler")=>1,(0,b"AmbientOcclusionSampler")=>2,_=>0};
    } Ok(seen==3)
}

pub(crate) fn shader_program(p: &Loaded, shader: usize) -> Result<Vec<Instruction>> {
    let table = p.directory.items.iter().find(|i| i.kind == "MATERIAL_TABLE_1").context("ND material table")?.payload_offset as usize;
    ensure!(shader < p.u32(table + 8)? as usize, "ND shader index");
    let fp = p.ptr(p.ptr(table + 0x1c)? + 16 * shader + 12)?;
    let (size, code) = (p.u32(fp)? as usize, p.u32(fp + 0x10)? as usize);
    ensure!(size > 0 && size <= 1 << 16 && code <= 1 << 16, "ND fragment program size");
    // +0 is the byte count starting at +code, not the end of this
    // record. The relocation table precedes the code; clipping its length
    // drops final light modulation and HDR packing from the cast eye shaders.
    let start = fp.checked_add(code).context("ND fragment program offset")?;
    let end = start.checked_add(size).context("ND fragment program end")?;
    Ok(decode(p.data.get(start..end).context("ND fragment program outside package")?))
}

/// Material texture indices for the two specular masks of the recovered
/// dual-Blinn normal/lighting program. Match both complete instruction
/// streams: FP 0x0310/0x0380 depends on the VP's two half-vector inputs.
/// Shader indices are package-local and reused by unrelated programs.
pub(crate) fn blinn_mask_slots(p: &Loaded, data: usize, normal_pass: usize) -> Result<Option<[u8; 2]>> {
    let table = p.directory.items.iter().find(|i| i.kind == "MATERIAL_TABLE_1").context("ND material table")?.payload_offset as usize;
    let shader = usize::from(p.u16(data)?);
    ensure!(shader < p.u32(table + 8)? as usize, "ND shader index");
    let row = p.ptr(table + 0x1c)? + shader * 16;
    let vp = p.ptr(row + 8)?;
    let fp = p.ptr(row + 12)?;
    let vp_len = usize::from(p.u16(vp)?) * 16;
    let fp_offset = p.u32(fp + 0x10)? as usize;
    if vp_len != 848 || (p.u32(fp)? as usize).checked_sub(fp_offset) != Some(1344) {
        return Ok(None);
    }
    let fingerprint = |base: usize, offset: usize, len: usize| -> Option<u64> {
        let start = base.checked_add(offset)?;
        Some(p.data.get(start..start.checked_add(len)?)?.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)))
    };
    if fingerprint(vp, p.u32(vp + 0x10)? as usize, vp_len) != Some(0xfba7_dc1f_939b_c357)
        || fingerprint(fp, fp_offset, 1344) != Some(0xcd6f_fb46_c73c_4920)
    {
        return Ok(None);
    }
    // The normal prepass reconstructs Z from the texture's red and green
    // channels, including for BC1, and feeds the main pass's world normal.
    let normal_shader = usize::from(p.u16(normal_pass)?);
    if normal_shader >= p.u32(table + 8)? as usize || p.u16(normal_pass + 0xc)? != 1 {
        return Ok(None);
    }
    let normal_fp = p.ptr(p.ptr(table + 0x1c)? + normal_shader * 16 + 12)?;
    let offset = p.u32(normal_fp + 0x10)? as usize;
    if (p.u32(normal_fp)? as usize).checked_sub(offset) != Some(384)
        || fingerprint(normal_fp, offset, 384) != Some(0xcaa6_8acd_d135_bc06)
    {
        return Ok(None);
    }
    let normal_rows = p.ptr(normal_pass + 0x14)?;
    let normal_count = usize::from(p.u16(normal_pass + 0xa)?);
    ensure!(normal_count <= 256, "ND normal binding count");
    let mut bound_normal = false;
    for r in 0..normal_count {
        let at = normal_rows + 16 * r;
        if p.u16(at)? == 1 && p.u16(at + 6)? == 0x0202 {
            bound_normal = p.u32(at + 12)? == 0;
        }
    }
    if !bound_normal {
        return Ok(None);
    }
    let mut slots = [None; 2];
    let rows = p.ptr(data + 0x14)?;
    let count = p.u16(data + 0xa)?;
    ensure!(count <= 256, "ND shader binding count");
    for r in 0..usize::from(count) {
        let at = rows + 16 * r;
        let unit = p.u16(at)?;
        if p.u16(at + 6)? == 0x0202 && (4..=5).contains(&unit) {
            // +12 selects the material sampler. Both texture units may
            // reference one image, even when the table has another entry.
            slots[usize::from(unit - 4)] = Some(u8::try_from(p.u32(at + 12)?)?);
        }
    }
    Ok(slots[0].zip(slots[1]).map(|(a, b)| [a, b]))
}

/// The upper layer of a two-layer blend.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Top {
    /// The pass sampler with this index.
    Sampler(u8),
    /// A colour the program computes (the `cliffwall-snow` programs: a
    /// light grey of 0.5 plus saturated terms).
    Computed,
}

/// What weighs the side layer against the top layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Weight {
    /// `saturate(1 − n.y)` of the normalised world normal input `TEX2`:
    /// the side layer on walls (the `train-wreck` snow programs).
    Slope,
    /// `saturate((mask.g − (1 + s)·m + 2s) / 2s)` with `m` the vertex
    /// mask (`COL0.x`, attribute 0x15) and `mask` the green channel of a
    /// pass sampler (`trn-wide-mountains-snow/rock-to-snow`, `s` =
    /// `g_fBlendSoftness`).
    Mask { sampler: u8, softness: f32 },
}

/// `colour = mix(top, side, weight)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerBlend {
    pub side: u8,
    pub top: Top,
    pub weight: Weight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrostUv { Diffuse, Secondary }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActorFrost { pub slots:[usize;3], pub uv:FrostUv }

/// Both costume-cloth FPs use the same snow equations and bindings. Their
/// one different instruction (+0xAF0, TEX global T0) reads TEX0.zw on the
/// winter coat and TEX0.xy on the injured train outfit. Match the actual
/// vertex program as well: the latter writes o7=v1.xyxy, not the extra atlas.
pub(crate) fn actor_frost_slots(p: &Loaded, data: usize) -> Result<Option<ActorFrost>> {
    let table = p.directory.items.iter().find(|i| i.kind == "MATERIAL_TABLE_1").context("ND material table")?.payload_offset as usize;
    let index = usize::from(p.u16(data)?);
    ensure!(index < p.u32(table + 8)? as usize, "ND frost shader outside table");
    let entry = p.ptr(table + 28)? + 16 * index;
    let (vp, fp) = (p.ptr(entry + 8)?, p.ptr(entry + 12)?);
    let lens = [usize::from(p.u16(vp)?) * 16, p.u32(fp)? as usize];
    let (uv,signatures)=match lens {
        [912,3600]=>(FrostUv::Secondary,[0x1161_587c_99e6_3876u64,0x81f5_8758_7f34_48c5]),
        [880,3600]=>(FrostUv::Diffuse,[0xf945_1c08_f973_bd9eu64,0x78fb_e978_662a_3d41]),
        _=>return Ok(None),
    };
    for ((prog, len), expected) in [vp, fp].into_iter().zip(lens).zip(signatures) {
        let start = prog + p.u32(prog + 16)? as usize;
        let code = p.data.get(start..start + len).context("ND frost program outside package")?;
        if code.iter().fold(0xcbf2_9ce4_8422_2325u64, |h,b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)) != expected {return Ok(None);}
    }
    let mut slots = [None; 3]; // slope/normal/base, in hardware register order below
    let mut mask = false;
    let table = p.ptr(data + 20)?;
    let count = usize::from(p.u16(data + 10)?);
    ensure!(count <= 256, "invalid frost bindings");
    for i in 0..count {
        let row = table + 16*i;
        let reg = p.u16(row)?;
        match p.u16(row + 6)? {
            0x201 if reg == 0 => {
                if let Ok(at) = p.ptr(row + 8) {mask = p.data.get(at..at+15) == Some(b"WetMaskSampler\0");}
            }
            0x202 => if let Some(slot) = [2,4,5].iter().position(|x| *x == reg) {
                slots[slot] = Some(p.u32(row + 12)? as usize);
            }
            _ => {}
        }
    }
    Ok(match (mask,slots) {(true,[Some(s),Some(n),Some(c)]) => Some(ActorFrost{slots:[s,n,c],uv}), _ => None})
}

/// Texture units 12 and up hold the light pre-pass buffers.
pub const FIRST_GLOBAL_UNIT: u8 = 12;

/// Recognize the hero's body-mask colour operation in the actual color pass:
/// MAD(base,strength,-base); MAD(mask,previous,base). Fragment constants
/// are relocated by parameter index via the shader's +0x18 table (u16 count,
/// u16 indices of 16-byte literal words). Class 0x0201 supplies the original
/// global sampler name. A wet-sounding texture or costume is not proof.
pub(crate) fn player_wet_diffuse(p:&Loaded,data:usize)->Result<Option<f32>>{
    let names=binding_names(p,data)?;let tbl=p.ptr(data+0x14)?;
    let mut unit=None;let mut strength=None;
    for (r,name) in names.iter().enumerate(){
        let k=tbl+16*r;let reg=p.u32(k)?>>16;
        match p.u32(k+4)?&65535{
            0x201 if p.ptr(k+8).ok().is_some_and(|o|p.data.get(o..o+20)==Some(b"WetMaskSamplerPlayer"))=>unit=Some(reg as u8),
            0x102 if name=="g_fWetMaskStrength" => strength=Some((reg as usize,p.f32(p.ptr(data+28)?+p.u32(k+8)? as usize)?)),
            _=>{}
        }
    }
    let (Some(unit),Some((param,factor)))=(unit,strength)else{return Ok(None)};
    let table=p.directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1").context("missing shader table")?.payload_offset as usize;
    let fp=p.ptr(p.ptr(table+28)?+16*((p.u32(data)?>>16)as usize)+12)?;
    if param>=p.u32(fp+20)? as usize{return Ok(None)}
    let offsets=fp+p.u32(fp+24+4*param)? as usize;
    let n=p.u16(offsets)? as usize;ensure!(n<=1024,"invalid FP literal table");
    let loc=(0..n).map(|i|p.u16(offsets+2+i*2).map(|v|usize::from(v)*16)).collect::<Result<Vec<_>>>()?;
    let ops=pass_program(p,data)?;let mut pc=0;let mut mask=None;
    for (i,ins) in ops.iter().enumerate(){
        let dst=Operand::Temp{half:ins.half,index:ins.dst};
        if ins.op==TEX && ins.texture==unit && ins.sources[0].operand==Operand::Input(4){
            mask=Some((dst,ins.mask));
        }else if let Some((wet,channels))=&mut mask{
            let a=&ins.sources;
            if ins.op==MAD && loc.contains(&(pc+16)) && a[1].operand==Operand::Const && a[0].operand==a[2].operand &&
                a[0].swizzle==a[2].swizzle && a[2].negate && !a[0].negate{
                let mut live=*channels;
                let mut src_lanes=[false;4];
                for k in 0..4{if ins.mask[k]{src_lanes[a[0].swizzle[k] as usize]=true;}}
                for next in &ops[i+1..]{
                    let b=&next.sources;
                    if next.op==MAD && b[0].operand==*wet && live[b[0].swizzle[0] as usize] && b[1].operand==dst &&
                        b[2].operand==a[0].operand && (0..3).all(|k|next.mask[k] && ins.mask[b[1].swizzle[k] as usize] &&
                            b[0].swizzle[k]==b[0].swizzle[0] && b[2].swizzle[k]==a[0].swizzle[b[1].swizzle[k] as usize]) {
                        return Ok(Some(factor));
                    }
                    let w=Operand::Temp{half:next.half,index:next.dst};
                    if (w==dst && (0..4).any(|k|next.mask[k]&&ins.mask[k])) ||
                       (w==a[0].operand && (0..4).any(|k|next.mask[k]&&src_lanes[k])) {break;}
                    if w==*wet{for k in 0..4{live[k]&=!next.mask[k];}}
                }
            }
            if dst==*wet{for k in 0..4{channels[k]&=!ins.mask[k];}}
        }
        pc+=if ins.constant.is_some(){32}else{16};
    }
    Ok(None)
}

/// The texture unit of each pass sampler, from the pass data's parameter
/// bindings (+0x14, count in the low half of word 2; 16-byte records `{u16
/// register, u16, u32 class, u32 value, u32 name}`): the k-th material
/// sampler binding (class low half 0x0202) gives sampler k + 1 its unit in
/// the high half of the record's first word; class 0x0201 binds global
/// buffers (pre-pass 12/13, the screen shadow). Sampler 0 is the shared
/// placeholder (`rock-to-snow`: rock → 2, mask → 0, snow → 3).
pub fn sampler_units(p: &Loaded, data: usize) -> Result<Vec<(u8, u8)>> {
    let n = (p.u32(data + 8)? & 0xffff) as usize;
    ensure!(n <= 256, "ND parameter binding count");
    let table = p.ptr(data + 0x14)?;
    let mut out = Vec::new();
    for r in 0..n {
        let at = table + 16 * r;
        if p.u32(at + 4)? & 0xffff == 0x0202 {
            let sampler = u8::try_from(out.len() + 1)?;
            out.push(((p.u32(at)? >> 16) as u8, sampler));
        }
    }
    Ok(out)
}

/// A weight term: the world normal's y, the vertex mask, or a texture
/// channel (unit, component).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Symbol {
    NormalY,
    VertexMask,
    Texture(u8, u8),
}

/// `Σ kᵢ·symbolᵢ + c`, saturated or not.
#[derive(Clone, Debug, PartialEq)]
struct Affine {
    terms: Vec<(Symbol, f32)>,
    c: f32,
    saturated: bool,
}

impl Affine {
    fn constant(c: f32) -> Self {
        Self { terms: Vec::new(), c, saturated: false }
    }
    fn symbol(s: Symbol) -> Self {
        Self { terms: vec![(s, 1.)], c: 0., saturated: false }
    }
    fn as_constant(&self) -> Option<f32> {
        self.terms.is_empty().then_some(self.c)
    }
    fn add(&self, o: &Self) -> Self {
        let mut terms = self.terms.clone();
        for (s, k) in &o.terms {
            match terms.iter_mut().find(|(t, _)| t == s) {
                Some(t) => t.1 += k,
                None => terms.push((*s, *k)),
            }
        }
        terms.retain(|(_, k)| k.abs() > 1e-7);
        Self { terms, c: self.c + o.c, saturated: false }
    }
    fn scale(&self, f: f32) -> Self {
        Self { terms: self.terms.iter().map(|(s, k)| (*s, k * f)).collect(), c: self.c * f, saturated: false }
    }
    fn coefficient(&self, s: Symbol) -> f32 {
        self.terms.iter().find(|(t, _)| *t == s).map_or(0., |t| t.1)
    }
}

/// What the recogniser knows of one register component.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Unknown,
    Affine(Affine),
    /// Component `k` of the normalised world normal.
    Normal(u8),
    Texture(u8, u8),
    /// `texture − other` (`None`: a computed value).
    Difference(u8, Option<u8>),
    Blend(LayerBlend),
}

/// Find a two-layer blend: a texture difference scaled by a recognised
/// weight and added back to its second term. Layers are reported as pass
/// sampler indices through `units` (texture unit, sampler).
pub fn layer_blend(code: &[Instruction], units: &[(u8, u8)]) -> Option<LayerBlend> {
    let sampler = |unit: u8| units.iter().find(|(u, _)| *u == unit).map(|(_, s)| *s);
    let blend = blend_units(code)?;
    Some(LayerBlend {
        side: sampler(blend.side)?,
        top: match blend.top {
            Top::Sampler(u) => Top::Sampler(sampler(u)?),
            Top::Computed => Top::Computed,
        },
        weight: match blend.weight {
            Weight::Mask { sampler: u, softness } => Weight::Mask { sampler: sampler(u)?, softness },
            w => w,
        },
    })
}

/// The weight an affine saturated value stands for (texture units).
fn weight_of(w: &Affine) -> Option<Weight> {
    if !w.saturated {
        return None;
    }
    let near = |a: f32, b: f32| (a - b).abs() < 1e-4 * (1. + b.abs());
    if w.terms.len() == 1 && near(w.coefficient(Symbol::NormalY), -1.) && near(w.c, 1.) {
        return Some(Weight::Slope);
    }
    // k·(mask − (1 + s)·m + 2s) with k = 1 / 2s.
    let (mask, k) = w.terms.iter().find_map(|(s, k)| match s {
        Symbol::Texture(u, 1) => Some((*u, *k)),
        _ => None,
    })?;
    let s = 1. / (2. * k);
    (w.terms.len() == 2 && k > 0. && near(w.coefficient(Symbol::VertexMask), -k * (1. + s)) && near(w.c, k * 2. * s)).then_some(Weight::Mask { sampler: mask, softness: s })
}

/// [`layer_blend`] in texture units.
fn blend_units(code: &[Instruction]) -> Option<LayerBlend> {
    let mut regs: std::collections::HashMap<(bool, u8), [Value; 4]> = std::collections::HashMap::new();
    let mut found = None;
    let mut found_colour: Option<LayerBlend> = None;
    for ins in code {
        // The component a source supplies to result component `k`, and
        // whether it is negated.
        let read = |s: &Source, k: usize| -> (Value, bool) {
            let c = usize::from(s.swizzle[k]);
            let v = match s.operand {
                Operand::Const => Value::Affine(Affine::constant(ins.constant.map_or(0., |c4| c4[c]))),
                Operand::Input(1) if c == 0 => Value::Affine(Affine::symbol(Symbol::VertexMask)),
                Operand::Input(_) => Value::Unknown,
                Operand::Temp { half, index } => regs.get(&(half, index)).map_or(Value::Unknown, |r| r[c].clone()),
            };
            (v, s.negate)
        };
        let signed = |(v, negate): (Value, bool)| match (v, negate) {
            (Value::Affine(a), true) => Value::Affine(a.scale(-1.)),
            (Value::Texture(..) | Value::Difference(..) | Value::Normal(_) | Value::Blend(_), true) => Value::Unknown,
            (v, _) => v,
        };
        let mut result: [Value; 4] = std::array::from_fn(|_| Value::Unknown);
        for (k, slot) in result.iter_mut().enumerate() {
            if !ins.mask[k] {
                continue;
            }
            let (a, b, c) = (signed(read(&ins.sources[0], k)), signed(read(&ins.sources[1], k)), signed(read(&ins.sources[2], k)));
            // `DIV` divides by the divisor's first component.
            let divisor = signed(read(&ins.sources[1], 0));
            let affine = |v: &Value| match v {
                Value::Normal(1) => Some(Affine::symbol(Symbol::NormalY)),
                Value::Texture(u, ch) => Some(Affine::symbol(Symbol::Texture(*u, *ch))),
                Value::Affine(a) => Some(a.clone()),
                _ => None,
            };
            *slot = match ins.op {
                MOV => a,
                TEX => Value::Texture(ins.texture, k as u8),
                NRM if ins.sources[0].operand == Operand::Input(INPUT_TEX2) => Value::Normal(ins.sources[0].swizzle[k]),
                NRM => match a {
                    Value::Normal(_) => Value::Normal(k as u8),
                    _ => Value::Unknown,
                },
                ADD => match (&a, read(&ins.sources[1], k)) {
                    (Value::Texture(t, _), (Value::Texture(u, _), true)) => Value::Difference(*t, Some(u)),
                    (Value::Texture(t, _), (Value::Unknown, true)) => Value::Difference(*t, None),
                    _ => match (affine(&a), affine(&b)) {
                        (Some(x), Some(y)) => Value::Affine(x.add(&y)),
                        _ => Value::Unknown,
                    },
                },
                MUL | DIV => {
                    let (x, y) = (affine(&a), affine(if ins.op == DIV { &divisor } else { &b }));
                    match (x, y) {
                        (Some(x), Some(y)) if ins.op == DIV => y.as_constant().filter(|d| *d != 0.).map_or(Value::Unknown, |d| Value::Affine(x.scale(1. / d))),
                        (Some(x), Some(y)) => match (x.as_constant(), y.as_constant()) {
                            (_, Some(f)) => Value::Affine(x.scale(f)),
                            (Some(f), _) => Value::Affine(y.scale(f)),
                            _ => Value::Unknown,
                        },
                        _ => Value::Unknown,
                    }
                }
                MAD => match (&a, &b, &c) {
                    (Value::Affine(w), Value::Difference(side, top), third) if weight_of(w).is_some() => {
                        let top = match (top, third) {
                            (Some(u), Value::Texture(v, _)) if u == v => Some(Top::Sampler(*u)),
                            (None, Value::Unknown) => Some(Top::Computed),
                            _ => None,
                        };
                        top.zip(weight_of(w)).map_or(Value::Unknown, |(top, weight)| Value::Blend(LayerBlend { side: *side, top, weight }))
                    }
                    _ => match (affine(&a), affine(&b), affine(&c)) {
                        (Some(x), Some(y), Some(z)) => match (x.as_constant(), y.as_constant()) {
                            (_, Some(f)) => Value::Affine(x.scale(f).add(&z)),
                            (Some(f), _) => Value::Affine(y.scale(f).add(&z)),
                            _ => Value::Unknown,
                        },
                        _ => Value::Unknown,
                    },
                },
                _ => Value::Unknown,
            };
            if ins.saturate {
                if let Value::Affine(x) = slot {
                    x.saturated = true;
                }
            }
            // A colour blend (written to x, y and z) wins over the
            // single-channel ones (the gold programs also blend their
            // specular mask).
            if let Value::Blend(s) = slot {
                let colour = ins.mask[..3].iter().all(|m| *m);
                if found.is_none() || colour && found_colour.is_none() {
                    found = Some(*s);
                }
                if colour {
                    found_colour.get_or_insert(*s);
                }
            }
        }
        let entry = regs.entry((ins.half, ins.dst)).or_insert_with(|| std::array::from_fn(|_| Value::Unknown));
        for (k, v) in result.into_iter().enumerate() {
            if ins.mask[k] {
                entry[k] = v;
            }
        }
    }
    found_colour.or(found)
}

/// A pass's named fragment-program constants (binding class 0x0102) from
/// its constant block (pass data +0x1c): `g_fSpecularScale_fSpecularExponentMax_fMetalness`,
/// `g_fBlendSoftness_fBlendOffset`, `g_cDiffuseIn`, … The names are
/// offsets into the package page holding the binding table.
pub fn pass_parameters(p: &Loaded, data: usize) -> Result<Vec<(String, [f32; 4])>> {
    let n = (p.u32(data + 8)? & 0xffff) as usize;
    ensure!(n <= 256, "ND parameter binding count");
    let table = p.ptr(data + 0x14)?;
    let Ok(constants) = p.ptr(data + 0x1c) else { return Ok(Vec::new()) };
    let pages: Vec<usize> = (0..p.directory.page_count).filter_map(|i| p.u32(44 + 12 * i).ok().map(|v| v as usize)).collect();
    let page = pages.iter().copied().filter(|s| *s <= table).max().context("ND binding table page")?;
    let mut out = Vec::new();
    for r in 0..n {
        let at = table + 16 * r;
        if p.u32(at + 4)? & 0xffff != 0x0102 {
            continue;
        }
        let value = p.u32(at + 8)? as usize;
        let name = binding_name(p, at, page)?;
        let v: Vec<f32> = (0..4).map(|k| p.f32(constants + value + 4 * k)).collect::<Result<_>>()?;
        out.push((name, [v[0], v[1], v[2], v[3]]));
    }
    Ok(out)
}

/// A material-constant binding's value: class low half 0x0002 holds an
/// offset into the pass constant block (+0x1c), like 0x0102 (the
/// `godrays-fog` material's `g_fDepthBlend` 0.5 at offset 0,
/// `g_fTransparencyFogScroll` (0, 0.075, 0, 0.35) at 0x10).
pub fn material_constant(p: &Loaded, data: usize, wanted: &str) -> Result<Option<[f32; 4]>> {
    let names = binding_names(p, data)?;
    let Some(r) = names.iter().position(|n| n == wanted) else { return Ok(None) };
    let at = p.ptr(data + 0x14)? + 16 * r;
    if !matches!(p.u32(at + 4)? & 0xffff, 0x0002 | 0x0102) {
        return Ok(None);
    }
    let base = p.ptr(data + 0x1c)? + p.u32(at + 8)? as usize;
    Ok(Some([p.f32(base)?, p.f32(base + 4)?, p.f32(base + 8)?, p.f32(base + 12)?]))
}

/// The names of every parameter binding of a pass (`{u16 register, u16,
/// u32 class, u32 value, u32 name}` at pass data +0x14).
pub fn binding_names(p: &Loaded, data: usize) -> Result<Vec<String>> {
    let n = (p.u32(data + 8)? & 0xffff) as usize;
    ensure!(n <= 256, "ND parameter binding count");
    let table = p.ptr(data + 0x14)?;
    let pages: Vec<usize> = (0..p.directory.page_count).filter_map(|i| p.u32(44 + 12 * i).ok().map(|v| v as usize)).collect();
    let page = pages.iter().copied().filter(|s| *s <= table).max().context("ND binding table page")?;
    (0..n).map(|r| binding_name(p, table + 16 * r, page)).collect()
}

/// A binding row's name: its +12 word is a relocated pointer to the string
/// in some packages (`particle.pak`) and an offset into the table's page
/// in others.
fn binding_name(p: &Loaded, row: usize, page: usize) -> Result<String> {
    let at = match p.ptr(row + 12) {
        Ok(ptr) => ptr,
        Err(_) => page + p.u32(row + 12)? as usize,
    };
    let bytes = p.data.get(at..).unwrap_or_default();
    let end = bytes.iter().take(128).position(|b| *b == 0).unwrap_or(0);
    Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(operand: Operand, swizzle: [u8; 4], negate: bool) -> Source {
        Source { operand, swizzle, negate }
    }
    fn ins(op: u8, saturate: bool, dst: u8, mask: [bool; 4], texture: u8, sources: [Source; 3], constant: Option<[f32; 4]>) -> Instruction {
        Instruction { op, saturate, half: true, dst, mask, texture, sources, constant }
    }

    #[test]
    fn recognises_two_texture_slope_blend() {
        let h = |i| Operand::Temp { half: true, index: i };
        let none = src(h(0), [0, 1, 2, 3], false);
        let xyz = [true, true, true, false];
        let w = [false, false, false, true];
        let x = [true, false, false, false];
        // From `trnwrk-snow-mod-cliff-cheap` (shader 34 of `train-wreck-b`).
        let code = vec![
            ins(TEX, false, 6, xyz, 1, [none; 3], None),
            ins(NRM, false, 5, xyz, 0, [src(Operand::Input(INPUT_TEX2), [0, 1, 2, 3], false), none, none], None),
            ins(ADD, false, 7, x, 0, [src(Operand::Const, [0; 4], false), src(Operand::Const, [1; 4], true), none], Some([0., 1., 0., 0.])),
            ins(MOV, false, 0, xyz, 0, [src(h(5), [0, 1, 2, 3], false), none, none], None),
            ins(NRM, false, 1, xyz, 0, [src(h(0), [0, 1, 2, 3], false), none, none], None),
            ins(ADD, false, 6, w, 0, [src(h(1), [1; 4], false), src(Operand::Const, [1; 4], true), none], Some([0., 1., 0., 0.])),
            ins(DIV, true, 6, w, 0, [src(h(6), [3; 4], false), src(h(7), [0; 4], false), none], None),
            ins(TEX, false, 5, xyz, 2, [none; 3], None),
            ins(ADD, false, 6, xyz, 0, [src(h(6), [0, 1, 2, 3], false), src(h(5), [0, 1, 2, 3], true), none], None),
            ins(MAD, false, 0, xyz, 0, [src(h(6), [3; 4], false), src(h(6), [0, 1, 2, 3], false), src(h(5), [0, 1, 2, 3], false)], None),
        ];
        assert_eq!(layer_blend(&code, &[(1, 1), (2, 2)]), Some(LayerBlend { side: 1, top: Top::Sampler(2), weight: Weight::Slope }));
    }

    #[test]
    fn decodes_swapped_halves() {
        // MOV R0.xyzw, TEX0 with the end bit: halves swapped in memory.
        let w0: u32 = (MOV as u32) << 24 | 0xf << 9 | 4 << 13 | 1;
        let w1: u32 = 1 | (0 << 9) | (1 << 11) | (2 << 13) | (3 << 15);
        let mut bytes = Vec::new();
        for w in [w0, w1, 0, 0] {
            bytes.extend_from_slice(&w.rotate_left(16).to_be_bytes());
        }
        let code = decode(&bytes);
        assert_eq!(code.len(), 1);
        assert_eq!(code[0].op, MOV);
        assert_eq!(code[0].sources[0].operand, Operand::Input(4));
        assert_eq!(code[0].sources[0].swizzle, [0, 1, 2, 3]);
    }
}
