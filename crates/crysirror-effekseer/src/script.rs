// SPDX-License-Identifier: MPL-2.0
//! Dynamic equations (Effekseer.InternalScript.cpp): a register machine
//! compiled by the editor. Registers below the register count are temporaries;
//! 0x1000..=0x1003 are the effect's dynamic inputs, 0x1100 the effect time in
//! seconds, 0x1200..=0x1204 the original parameter components and the parent's
//! living time in seconds.
use crate::reader::Reader;
use crate::value::{Rand, rand_lcg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Global,
    Local,
}

#[derive(Clone, Debug)]
struct Op {
    kind: i32,
    inputs: Vec<i32>,
    outputs: Vec<usize>,
    attributes: Vec<i32>,
}

/// A loaded equation. An equation the original rejects is kept invalid and
/// evaluates to zeros, as the original's `Execute` does.
#[derive(Clone, Debug)]
pub struct Script {
    pub phase: Phase,
    registers: usize,
    ops: Vec<Op>,
    outputs: [i32; 4],
    valid: bool,
}

fn valid_operator(v: i32) -> bool {
    matches!(v, 0..=5 | 11..=12 | 21..=22 | 31..=32 | 50)
}

impl Script {
    pub fn invalid() -> Self {
        Self { phase: Phase::Local, registers: 0, ops: Vec::new(), outputs: [0; 4], valid: false }
    }
    fn valid_register(&self, i: i32) -> bool {
        i >= 0 && ((i as usize) < self.registers || (0x1000..=0x1003).contains(&i) || i == 0x1100 || (0x1200..=0x1204).contains(&i))
    }
    pub fn load(data: &[u8]) -> Self {
        Self::parse(data).unwrap_or_else(|p| p)
    }
    /// Err carries the partially read (invalid) script whose phase the
    /// original still reports.
    fn parse(data: &[u8]) -> Result<Self, Self> {
        let mut s = Self::invalid();
        if data.is_empty() {
            return Err(s);
        }
        let mut r = Reader::new(data);
        let head = (|| Some((r.i32().ok()?, r.i32().ok()?, r.i32().ok()?, r.i32().ok()?, r.i32s::<4>().ok()?)))();
        let Some((_version, phase, registers, op_count, outputs)) = head else { return Err(s) };
        s.phase = if phase == 0 { Phase::Global } else { Phase::Local };
        if registers < 0 {
            return Err(s);
        }
        s.registers = registers as usize;
        s.outputs = outputs;
        if !outputs.iter().all(|&o| s.valid_register(o)) {
            return Err(s);
        }
        // The operator block is the rest of the data and must be consumed
        // exactly.
        let ops = &data[r.pos..];
        let mut o = Reader::new(ops);
        for _ in 0..op_count.max(0) {
            let parsed = (|| {
                let kind = o.i32().ok()?;
                let (ni, no, na) = (o.i32().ok()?, o.i32().ok()?, o.i32().ok()?);
                let read = |o: &mut Reader, n: i32| (0..n.max(0)).map(|_| o.i32().ok()).collect::<Option<Vec<_>>>();
                Some((kind, read(&mut o, ni)?, read(&mut o, no)?, read(&mut o, na)?))
            })();
            let Some((kind, inputs, outputs, attributes)) = parsed else { return Err(s) };
            if !valid_operator(kind) || !inputs.iter().all(|&i| s.valid_register(i)) || !outputs.iter().all(|&i| i >= 0 && (i as usize) < s.registers) {
                return Err(s);
            }
            s.ops.push(Op { kind, inputs, outputs: outputs.into_iter().map(|i| i as usize).collect(), attributes });
        }
        if o.remaining() != 0 {
            return Err(s);
        }
        s.valid = true;
        Ok(s)
    }
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    pub fn execute(&self, externals: [f32; 4], globals: [f32; 1], locals: [f32; 5], rand: &mut Rand) -> [f32; 4] {
        if !self.valid {
            return [0.; 4];
        }
        let mut regs = vec![0f32; self.registers];
        let get = |regs: &[f32], i: i32| -> f32 {
            let u = i as usize;
            if u < regs.len() {
                regs[u]
            } else if (0x1000..=0x1003).contains(&i) {
                externals[u - 0x1000]
            } else if i == 0x1100 {
                globals[0]
            } else {
                locals[u - 0x1200]
            }
        };
        for op in &self.ops {
            if op.inputs.len() > 8 {
                return [0.; 4];
            }
            let mut t = [0f32; 8];
            for (j, &i) in op.inputs.iter().enumerate() {
                t[j] = get(&regs, i);
            }
            for (j, &out) in op.outputs.iter().enumerate() {
                // Per-output inputs index past 8 in the original read
                // uninitialised stack; this reads zero instead.
                let tj = t.get(j).copied().unwrap_or(0.);
                regs[out] = match op.kind {
                    1 => t[0] + t[1],
                    2 => t[0] - t[1],
                    3 => t[0] * t[1],
                    4 => t[0] / t[1],
                    5 => t[0] % t[1],
                    21 => tj.sin(),
                    22 => tj.cos(),
                    11 => t[0],
                    12 => -t[0],
                    31 => rand.next(),
                    32 => {
                        let mut seed = (tj * 1024. * 8.) as i32;
                        rand_lcg(&mut seed) as f32
                    }
                    50 => {
                        if t[1] >= t[0] {
                            1.
                        } else {
                            0.
                        }
                    }
                    _ => f32::from_bits(op.attributes.first().copied().unwrap_or(0) as u32),
                };
            }
        }
        self.outputs.map(|o| get(&regs, o))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn words(w: &[i32]) -> Vec<u8> {
        w.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
    #[test]
    fn constant_plus_input() {
        // r0 = 2.0; r1 = r0 + local[0]; outputs r1, external 1, time, parent life.
        let d = words(&[1, 1, 2, 2, 1, 0x1001, 0x1100, 0x1204, 0, 0, 1, 1, 0, 2.0f32.to_bits() as i32, 1, 2, 1, 0, 0, 0x1200, 1]);
        let s = Script::load(&d);
        assert!(s.is_valid());
        let out = s.execute([0., 7., 0., 0.], [3.], [5., 0., 0., 0., 9.], &mut Rand::new(1));
        assert_eq!(out, [7., 7., 3., 9.]);
        // Trailing bytes after the declared operators invalidate it.
        let mut bad = d.clone();
        bad.extend([0, 0, 0, 0]);
        assert!(!Script::load(&bad).is_valid());
    }
}
