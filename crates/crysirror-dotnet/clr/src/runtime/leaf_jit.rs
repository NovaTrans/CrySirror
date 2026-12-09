//! Opt-in Darwin arm64 experiment for CIL comparison-and-select leaves.
//! Only the two complete, forward-only CIL shapes below reach native code.
use super::*;
use crate::metadata::TypeSig;
use memmap2::{Mmap, MmapMut};
use std::sync::atomic::{AtomicU64, Ordering};

unsafe extern "C" {
    fn getpagesize() -> std::ffi::c_int;
    fn sys_icache_invalidate(start: *const std::ffi::c_void, len: usize);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Select {
    float: bool,
    condition: u32,
    taken_is_left: bool,
}

impl Select {
    fn detect(sig: &MethodSig, body: &MethodBody) -> Option<Self> {
        let ty = &sig.return_type;
        if sig.has_this
            || sig.explicit_this
            || sig.generic_arity != 0
            || sig.calling_convention != 0
            || sig.sentinel.is_some()
            || sig.params.len() != 2
            || &sig.params[0] != ty
            || &sig.params[1] != ty
            || body.locals.as_slice() != std::slice::from_ref(ty)
            || !body.exception_clauses.is_empty()
            || body.max_stack < 2
        {
            return None;
        }
        let float = match ty {
            TypeSig::R4 => true,
            TypeSig::I4 => false,
            _ => return None,
        };
        // nop; ldarg.0; ldarg.1; conditional branch; load one argument
        // on either edge; stloc.0; branch to ldloc.0; ret.
        // Match all offsets, including the unconditional branches.
        let (condition, taken_is_left) = match body.code.as_slice() {
            [0, 2, 3, op, 3, 3, 0x2b, 1, 2, 0x0a, 0x2b, 0, 6, 0x2a] => (
                match op {
                    0x30 => 12, // bgt.s: GT
                    0x32 => {
                        if float {
                            4
                        } else {
                            11
                        }
                    } // blt.s: MI for ordered floats, LT for signed integers
                    _ => return None,
                },
                true,
            ),
            [
                0,
                2,
                3,
                op,
                6,
                0,
                0,
                0,
                2,
                0x38,
                1,
                0,
                0,
                0,
                3,
                0x0a,
                0x38,
                0,
                0,
                0,
                0,
                6,
                0x2a,
            ] => (
                match op {
                    0x41 => {
                        if float {
                            5
                        } else {
                            2
                        }
                    } // bge.un: PL includes unordered; HS for integers
                    0x43 => {
                        if float {
                            13
                        } else {
                            9
                        }
                    } // ble.un: LE includes unordered; LS for integers
                    _ => return None,
                },
                false,
            ),
            _ => return None,
        };
        Some(Self {
            float,
            condition,
            taken_is_left,
        })
    }
}

#[derive(Debug)]
pub(super) struct Kernel {
    shape: Select,
    code: Mmap,
    calls: AtomicU64,
}

impl Kernel {
    fn compile(shape: Select) -> std::io::Result<Self> {
        // Eight possible closed shapes per domain, each owns one W^X page.
        let page = unsafe { getpagesize() } as usize;
        let mut writable = MmapMut::map_anon(page)?;
        let mut words = Vec::with_capacity(9);
        if shape.float {
            words.extend([0x1e270000, 0x1e270021, 0x1e212000]); // fmov s0,w0; fmov s1,w1; fcmp s0,s1
        } else {
            words.push(0x6b01001f); // cmp w0,w1
        }
        let cond = shape.condition << 12;
        // Executed CIL instructions before ret: 8 on the taken edge, 9 otherwise.
        words.extend([0x52800102, 0x52800123, 0x1a830042 | cond]);
        // Select integer bits, preserving signed zero and the original NaN payload.
        let args = if shape.taken_is_left {
            0x1a810000
        } else {
            0x1a800020
        };
        words.extend([args | cond, 0xaa028000, 0xd65f03c0]); // csel; orr x0,x0,x2,lsl #32; ret
        for (dst, word) in writable.chunks_exact_mut(4).zip(&words) {
            dst.copy_from_slice(&word.to_le_bytes());
        }
        let code = writable.make_exec()?;
        // SAFETY: the mapping is live, page aligned and now immutable/executable.
        unsafe { sys_icache_invalidate(code.as_ptr().cast(), words.len() * 4) };
        Ok(Self {
            shape,
            code,
            calls: AtomicU64::new(0),
        })
    }

    fn run(&self, args: &[Value]) -> Option<(Value, u16)> {
        let (a, b) = match (self.shape.float, args) {
            (true, [Value::F32(a), Value::F32(b)]) => (a.to_bits(), b.to_bits()),
            (false, [Value::I32(a), Value::I32(b)]) => (*a as u32, *b as u32),
            _ => return None,
        };
        // SAFETY: compile emits only a leaf under the Darwin C ABI, two 32-bit
        // inputs, one 64-bit output, caller-saved registers, no memory operands.
        let f: unsafe extern "C" fn(u32, u32) -> u64 =
            unsafe { std::mem::transmute(self.code.as_ptr()) };
        let result = unsafe { f(a, b) };
        self.calls.fetch_add(1, Ordering::Relaxed);
        let value = if self.shape.float {
            Value::F32(f32::from_bits(result as u32))
        } else {
            Value::I32(result as i32)
        };
        Some((value, (result >> 32) as u16))
    }
}

#[derive(Default)]
pub(super) struct Cache {
    kernels: Vec<Arc<Kernel>>,
    unavailable: bool,
}

impl Cache {
    pub(super) fn from_env() -> Option<Self> {
        (std::env::var_os("CRYSIRROR_CLR_LEAF_JIT").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(Self::default)
    }
    pub(super) fn prepare(&mut self, sig: &MethodSig, body: &MethodBody) -> Option<Arc<Kernel>> {
        let shape = Select::detect(sig, body)?;
        if let Some(k) = self.kernels.iter().find(|k| k.shape == shape) {
            return Some(k.clone());
        }
        if self.unavailable {
            return None;
        }
        match Kernel::compile(shape) {
            Ok(k) => {
                let k = Arc::new(k);
                self.kernels.push(k.clone());
                Some(k)
            }
            Err(e) => {
                self.unavailable = true;
                eprintln!("CLR leaf JIT unavailable: {e}");
                None
            }
        }
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        eprintln!(
            "CLR leaf JIT: {} kernels, {} executable bytes, {} calls",
            self.kernels.len(),
            self.kernels.iter().map(|k| k.code.len()).sum::<usize>(),
            self.kernels
                .iter()
                .map(|k| k.calls.load(Ordering::Relaxed))
                .sum::<u64>()
        );
    }
}

impl Runtime {
    pub(super) fn try_leaf_jit(&mut self, id: u64) -> VmResult<()> {
        let remaining = self
            .config
            .max_steps
            .unwrap_or(u64::MAX)
            .saturating_sub(self.steps);
        if self.thread_quantum > 117 || remaining < 10 {
            return Ok(());
        }
        // Use the interpreter whenever a scheduler handoff or instruction budget
        // could split the leaf. GC sees a normal frame before its first instruction.
        self.gc_safepoint()?;
        let f = self.frame_mut(id)?;
        if let Some((value, count)) = f.leaf.as_ref().and_then(|k| k.run(&f.args)) {
            f.locals[0] = value.clone();
            f.stack.push(value);
            f.pc = f.body.code.len() - 1;
            f.last_pc = f.pc - 1;
            self.thread_quantum += count;
            self.steps += u64::from(count);
        }
        Ok(())
    }
}
