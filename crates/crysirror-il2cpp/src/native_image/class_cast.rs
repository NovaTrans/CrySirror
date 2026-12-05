// SPDX-License-Identifier: MPL-2.0
//! v27 AMD64 class casts. A statically assignable managed reference, including
//! null, passes both the hierarchy-depth and the ancestor-slot checks.
use super::{Decoder, Emitter, class_access::Pointer};
use anyhow::{Context, Result, ensure};

impl Emitter<'_> {
    pub(super) fn assignable_cast(&mut self,d:&mut Decoder<'_>) -> Result<bool> {
        let code=&d.input[d.pc..];
        if !code.starts_with(&[0x48,0x85,0xc0]) || d.pointers[8]!=d.pointers[0] {return Ok(false)}
        let Some(source @ Pointer::Object{owner:Some(owner),..})=d.pointers[0] else {return Ok(false)};
        let (target_reg,header,first,last): (usize,&[u8],bool,bool) = if code.starts_with(&[0x48,0x85,0xc0,0x75,6,0x33,0xdb,0x8b,0xd3,0xeb,0x2e]){
            (9,&code[..11],true,false)
        } else if code.starts_with(&[0x48,0x85,0xc0,0x75,5,0x48,0x8b,0xd3,0xeb,0x32]){
            (9,&code[..10],false,false)
        } else if code.starts_with(&[0x48,0x85,0xc0,0x74,0x26]){
            (2,&code[..5],false,true)
        } else {return Ok(false)};
        let Some(Pointer::Class(slot))=d.pointers[target_reg] else{return Ok(false)};
        if !self.resolver.assignable_to(owner,slot)? {return Ok(false)}
        if !first && d.pointers[3]!=Some(Pointer::Null) {return Ok(false)}
        let mut pos=header.len();
        let mut take=|bytes:&[u8]|->Result<()>{
            ensure!(code.get(pos..pos+bytes.len())==Some(bytes),"unexpected class-cast instruction");
            pos+=bytes.len(); Ok(())
        };
        if last {take(&[0x48,0x8b,0,0x0f,0xb6,0x8a])?} else {take(&[0x48,0x8b,0,0x41,0x0f,0xb6,0x89])?}
        take(&[0x2c,1,0,0,0x38,0x88,0x2c,1,0,0])?;
        let mut reject=None;
        for stage in 0..2 {
            let condition=if stage==0 {2} else {5};
            let len=if last {2} else {6};
            let branch=code.get(pos..pos+len).context("truncated class-cast branch")?;
            let disp=if last{
                ensure!(branch[0]==0x70+condition);
                i32::from(branch[1] as i8)
            }else{
                ensure!(branch[..2]==[0x0f,0x80+condition]);
                i32::from_le_bytes(branch[2..6].try_into()?)
            };
            pos+=len;
            let target=(d.pc+pos).checked_add_signed(disp as isize).context("invalid cast target")?;
            ensure!(target<d.input.len() && reject.replace(target).is_none_or(|prev|prev==target),"inconsistent cast failure target");
            if stage==0{
                let ops=if last{&[0x48,0x8b,0x80,0xc8,0,0,0,0x48,0x39,0x54,0xc8,0xf8]}else{&[0x48,0x8b,0x80,0xc8,0,0,0,0x4c,0x39,0x4c,0xc8,0xf8]};
                ensure!(code.get(pos..pos+ops.len())==Some(ops),"invalid class hierarchy comparison");
                pos+=ops.len();
            }
        }
        let suffix:&[u8]=if first{&[0x33,0xdb,0x49,0x8b,0xd0]}else if last{&[0x84,0xdb,0x49,0x0f,0x44,0xd8]}else{&[0x84,0xdb,0x48,0x8b,0xd3,0x49,0x0f,0x44,0xd0]};
        ensure!(code.get(pos..pos+suffix.len())==Some(suffix));
        pos+=suffix.len();
        ensure!(pos==header.len()+usize::from(*header.last().unwrap()),"class cast branches disagree on join");
        if first {d.tag_pointer(3,Pointer::Null)?}
        d.tag_pointer(if last{3}else{2},source)?;
        // RAX and RCX contain native hierarchy temporaries on the non-null path.
        for reg in [0,1]{d.regs[reg]=None;d.pointers[reg]=None;d.low[reg]=None;}
        d.pc+=pos;
        Ok(true)
    }
}
