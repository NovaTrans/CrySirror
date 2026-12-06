// SPDX-License-Identifier: MPL-2.0
//! System.HashCode holds its incremental xxHash32 state in the managed value.
//! Struct copies and boxing therefore take independent snapshots.
use super::*;
use std::hash::{BuildHasher, RandomState};
use std::sync::OnceLock;

const P1: u32 = 2_654_435_761;
const P2: u32 = 2_246_822_519;
const P3: u32 = 3_266_489_917;
const P4: u32 = 668_265_263;
const P5: u32 = 374_761_393;
const FIRST_FIELD: u32 = 0xfb00_0400;

fn seed() -> u32 {
    static SEED: OnceLock<u32> = OnceLock::new();
    *SEED.get_or_init(|| RandomState::new().hash_one(0u32) as u32)
}

#[derive(Default)]
struct State {
    count: u32,
    lanes: [u32; 4],
    tail: [u32; 3],
}

impl State {
    fn push(&mut self, word: u32) {
        let n = (self.count & 3) as usize;
        self.count = self.count.wrapping_add(1);
        if n < 3 {
            self.tail[n] = word;
        } else {
            if self.count == 4 {
                let s = seed();
                self.lanes = [
                    s.wrapping_add(P1).wrapping_add(P2),
                    s.wrapping_add(P2),
                    s,
                    s.wrapping_sub(P1),
                ];
            }
            for (lane, input) in
                self.lanes
                    .iter_mut()
                    .zip([self.tail[0], self.tail[1], self.tail[2], word])
            {
                *lane = lane
                    .wrapping_add(input.wrapping_mul(P2))
                    .rotate_left(13)
                    .wrapping_mul(P1);
            }
        }
    }

    fn finish(&self) -> i32 {
        let mut h = if self.count < 4 {
            seed().wrapping_add(P5)
        } else {
            self.lanes
                .iter()
                .zip([1, 7, 12, 18])
                .fold(0u32, |h, (lane, n)| h.wrapping_add(lane.rotate_left(n)))
        };
        h = h.wrapping_add(self.count.wrapping_mul(4));
        for &word in &self.tail[..(self.count & 3) as usize] {
            h = h
                .wrapping_add(word.wrapping_mul(P3))
                .rotate_left(17)
                .wrapping_mul(P4);
        }
        h ^= h >> 15;
        h = h.wrapping_mul(P2);
        h ^= h >> 13;
        h = h.wrapping_mul(P3);
        (h ^ (h >> 16)) as i32
    }

    fn read(vm: &Runtime, this: &Value) -> Result<Self> {
        let s = vm.modern_record(this)?;
        let mut words = [0; 8];
        for (i, word) in words.iter_mut().enumerate() {
            if let Some(value) = s.fields.get(&field(&s.ty, FIRST_FIELD + i as u32)) {
                *word = value.as_i32()? as u32;
            }
        }
        Ok(Self {
            count: words[0],
            lanes: [words[1], words[2], words[3], words[4]],
            tail: [words[5], words[6], words[7]],
        })
    }

    fn store(self, vm: &mut Runtime, e: &ExternalMethod, this: &Value) -> Result<()> {
        let mut s = StructValue::new(e.owner.clone());
        for (i, v) in [self.count]
            .into_iter()
            .chain(self.lanes)
            .chain(self.tail)
            .enumerate()
        {
            s.fields
                .insert(field(&s.ty, FIRST_FIELD + i as u32), Value::I32(v as i32));
        }
        vm.write_modern_value(this, Value::Struct(Box::new(s)))
    }
}

pub(super) fn combine(items: &[i32]) -> i32 {
    let mut state = State::default();
    for &item in items {
        state.push(item as u32);
    }
    state.finish()
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let sig = &e.signature;
    let params = &sig.params;
    match (
        e.name.as_str(),
        sig.has_this,
        params.as_slice(),
        &sig.return_type,
    ) {
        ("Combine", false, ps, TypeSig::I4)
            if (1..=8).contains(&ps.len())
                && ps.len() == e.method_args.len()
                && ps
                    .iter()
                    .enumerate()
                    .all(|(i, p)| *p == TypeSig::MVar(i as u32)) =>
        {
            let mut state = State::default();
            for (value, ty) in args.iter().zip(&e.method_args) {
                state.push(vm.linq_hash(ty, value, &Value::Null)? as u32);
            }
            Ok(Some(Value::I32(state.finish())))
        }
        ("Add", true, [TypeSig::MVar(0), ..], TypeSig::Void)
            if e.method_args.len() == 1 && matches!(params.len(), 1 | 2) =>
        {
            let ty = &e.method_args[0];
            if params.len() == 2 {
                let comparer = vm.resolve_sig(e.assembly, &params[1], &[], &e.method_args)?;
                if vm.base_type_name(&comparer)? != "System.Collections.Generic.IEqualityComparer`1"
                    || comparer.generic_args.as_slice() != std::slice::from_ref(ty)
                {
                    return Err(unsupported(e));
                }
            }
            let word = vm.linq_hash(ty, &args[1], args.get(2).unwrap_or(&Value::Null))?;
            let mut state = State::read(vm, &args[0])?;
            state.push(word as u32);
            state.store(vm, e, &args[0])?;
            Ok(None)
        }
        ("AddBytes", true, [p], TypeSig::Void) => {
            let ty = vm.resolve_sig(e.assembly, p, &[], &[])?;
            if vm.base_type_name(&ty)? != "System.ReadOnlySpan`1"
                || ty.generic_args != [TypeHandle::builtin(5)]
            {
                return Err(unsupported(e));
            }
            vm.span_validate(&args[1])?;
            let (_, _, _, len) = vm.span_parts(&args[1])?;
            let mut state = State::read(vm, &args[0])?;
            vm.charge_bulk_steps(len as u64)?;
            let mut word = [0; 4];
            for i in 0..len {
                word[(i & 3) as usize] = vm
                    .read_byref(&vm.span_element_address(&args[1], i)?)?
                    .as_i32()? as u8;
                if i & 3 == 3 {
                    state.push(u32::from_le_bytes(word));
                }
            }
            for &b in &word[..(len & 3) as usize] {
                state.push(u32::from(b));
            }
            state.store(vm, e, &args[0])?;
            Ok(None)
        }
        ("ToHashCode", true, [], TypeSig::I4) => {
            Ok(Some(Value::I32(State::read(vm, &args[0])?.finish())))
        }
        ("GetHashCode", true, [], TypeSig::I4)
        | ("Equals", true, [TypeSig::Object], TypeSig::Bool) => Err(managed(
            "System.NotSupportedException",
            "HashCode is a mutable accumulator",
        )
        .into()),
        _ => Err(unsupported(e)),
    }
}
