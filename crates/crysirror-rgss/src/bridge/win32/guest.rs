// SPDX-License-Identifier: MPL-2.0
//! Guest x86 execution: threads, calls into guest code, import thunks and
//! structured exception handling. Guest code runs on `crysirror_x86` over
//! the process address space; imports trap to the same implementations as
//! Ruby `Win32API` calls. Guest threads are scheduled cooperatively: a
//! thread runs until it blocks in an import, and runs again while the main
//! thread waits or presents a frame.
use super::{dword, kernel, route, state};
use anyhow::{Result, bail, ensure};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{process, virtual_memory::AddressSpace};
use crysirror_x86::{Bus, Cpu, EAX, EBP, EDX, ESP, Fault, Stop, status};
use std::time::{Duration, Instant};

/// Return sentinels: one 16-byte slot per nested guest call.
const SENTINEL_BASE: u32 = 0x7ffd_0000;
const SENTINEL_END: u32 = 0x7ffe_0000;
const STACK_SIZE: u32 = 1 << 20;
const SLICE: u64 = 1_000_000;

struct MemBus<'a>(&'a mut AddressSpace);
impl Bus for MemBus<'_> {
    fn read(&mut self, a: u32, out: &mut [u8]) -> Result<(), ()> {
        self.0.read(a, out).map_err(|_| ())
    }
    fn write(&mut self, a: u32, data: &[u8]) -> Result<(), ()> {
        self.0.write(a, data).map_err(|_| ())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::bridge) enum Block {
    Running,
    /// Sleeping until the deadline.
    Sleep(Instant),
    /// Re-executes its blocking import when scheduled.
    Retry,
    Done,
}

pub(in crate::bridge) struct Thread {
    pub cpu: Cpu,
    pub id: u32,
    /// Manual-reset event signaled when the thread ends.
    pub handle: u32,
    pub exit: u32,
    pub block: Block,
    pub suspended: u32,
    pub teb: u32,
    /// DLL_THREAD_ATTACH is still to be delivered on this thread.
    attach_pending: bool,
}

#[derive(Default)]
pub(in crate::bridge) struct GuestState {
    pub threads: Vec<Thread>,
    pub current: usize,
    depth: u32,
    ready: bool,
    scheduling: bool,
}

/// How a guest call ended.
pub(in crate::bridge) enum Return {
    Value(u32),
    /// Control left through an outer frame's return sentinel (a longjmp or
    /// an exception handler resuming an outer function).
    Unwound(u32),
}

fn is_trap(eip: u32) -> bool {
    let (lo, hi) = process::Process::module_range();
    (lo..hi).contains(&eip) || (SENTINEL_BASE..SENTINEL_END).contains(&eip)
}

fn new_thread(vm: &mut Vm, id: u32) -> Result<Thread> {
    let b = state(vm)?;
    let stack = b.win32_memory.alloc(0, STACK_SIZE, 0x3000, 4).map_err(|e| anyhow::anyhow!("guest stack ({e})"))?;
    let teb = if id == process::THREAD_ID {
        kernel::teb(vm).map_err(|e| anyhow::anyhow!("TEB ({e})"))?
    } else {
        let teb = state(vm)?.win32_memory.alloc(0, 0x1000, 0x3000, 4).map_err(|e| anyhow::anyhow!("TEB ({e})"))?;
        let mut main = vec![0u8; 0x1000];
        let main_teb = kernel::teb(vm).map_err(|e| anyhow::anyhow!("TEB ({e})"))?;
        let mem = &mut state(vm)?.win32_memory;
        let _ = mem.read(main_teb, &mut main);
        let _ = mem.write(teb, &main);
        super::native::thread_created(vm, teb).map_err(|e| anyhow::anyhow!("thread TLS ({e})"))?;
        teb
    };
    let mem = &mut state(vm)?.win32_memory;
    for (offset, value) in [(0u32, u32::MAX), (4, stack + STACK_SIZE), (8, stack), (0x18, teb), (0x24, id)] {
        let _ = mem.write(teb + offset, &value.to_le_bytes());
    }
    let mut cpu = Cpu::default();
    // Windows starts threads with x87 precision control at 53 bits.
    cpu.fpu.control = 0x027f;
    cpu.regs[ESP] = stack + STACK_SIZE - 16;
    cpu.fs_base = teb;
    let handle = state(vm)?.win32_events.create(&[], true, false).map_err(|e| anyhow::anyhow!("thread object ({e})"))?.0;
    let attach_pending = id != process::THREAD_ID;
    Ok(Thread { cpu, id, handle, exit: 259, block: Block::Running, suspended: 0, teb, attach_pending })
}

fn init(vm: &mut Vm) -> Result<()> {
    if state(vm)?.guest.ready {
        return Ok(());
    }
    let (lo, hi) = process::Process::module_range();
    let mem = &mut state(vm)?.win32_memory;
    // Unresolved-import traps read as zero data (a data import such as
    // msvcrt `_adjust_fdiv`); the other module thunks are never mapped.
    let (unresolved, end) = process::Process::unresolved_range();
    debug_assert!(lo < unresolved && end == hi);
    let _ = mem.reserve_system(lo, unresolved);
    let _ = mem.alloc(unresolved, end - unresolved, 0x3000, 2);
    let _ = mem.reserve_system(SENTINEL_BASE, SENTINEL_END);
    let main = new_thread(vm, process::THREAD_ID)?;
    let g = &mut state(vm)?.guest;
    g.threads.push(main);
    g.ready = true;
    Ok(())
}

/// Prepare the guest CPU (main thread) before running module entry points.
pub(in crate::bridge) fn ready(vm: &mut Vm) -> Result<()> {
    init(vm)
}

/// TEBs of every guest thread (the main thread's even before guest code ran).
pub(in crate::bridge) fn tebs(vm: &mut Vm) -> Result<Vec<u32>> {
    let main = kernel::teb(vm).map_err(|e| anyhow::anyhow!("TEB ({e})"))?;
    let mut all = vec![main];
    all.extend(state(vm)?.guest.threads.iter().map(|t| t.teb).filter(|&t| t != main));
    Ok(all)
}

/// The running guest thread's identifier (the main thread outside guest code).
pub(in crate::bridge) fn current_thread(vm: &mut Vm) -> u32 {
    state(vm).ok().and_then(|b| b.guest.threads.get(b.guest.current).map(|t| t.id)).unwrap_or(process::THREAD_ID)
}

fn cpu(vm: &mut Vm) -> Result<&mut Cpu> {
    let g = &mut state(vm)?.guest;
    let i = g.current;
    Ok(&mut g.threads[i].cpu)
}

/// Run the current thread until `sentinel`, dispatching imports and faults.
fn run_until(vm: &mut Vm, sentinel: u32) -> Result<Return> {
    loop {
        let stop = {
            let b = state(vm)?;
            let i = b.guest.current;
            let (threads, mem) = (&mut b.guest.threads, &mut b.win32_memory);
            threads[i].cpu.run(&mut MemBus(mem), SLICE, &is_trap)
        };
        match stop {
            Stop::Trap(e) if e == sentinel => return Ok(Return::Value(cpu(vm)?.regs[EAX])),
            Stop::Trap(e) if (SENTINEL_BASE..SENTINEL_END).contains(&e) => {
                if e > sentinel {
                    return Ok(Return::Unwound(e));
                }
                bail!("guest code returned through an inner call frame at {e:#010x}");
            }
            Stop::Trap(e) => {
                if let Some(r) = import(vm, e)? {
                    return Ok(r);
                }
            }
            Stop::Budget => {
                state(vm)?.check_open()?;
            }
            Stop::Fault(f) => {
                if let Some(r) = dispatch_exception(vm, f, None)? {
                    return Ok(r);
                }
            }
        }
    }
}

/// Call guest code at `address` with stdcall/cdecl arguments; `regs`
/// overrides registers on entry (EBP for SEH filters and funclets).
pub(in crate::bridge) fn call_regs(vm: &mut Vm, address: u32, args: &[u32], regs: &[(usize, u32)]) -> Result<Return> {
    init(vm)?;
    let g = &mut state(vm)?.guest;
    if g.depth >= (SENTINEL_END - SENTINEL_BASE) / 16 - 1 {
        bail!("guest call nesting is too deep");
    }
    g.depth += 1;
    let sentinel = SENTINEL_BASE + (0x1000 - g.depth) * 16;
    let saved = cpu(vm)?.clone();
    let chain_head = read_u32(vm, saved.fs_base).ok();
    let result = (|| -> Result<Return> {
        let b = state(vm)?;
        let i = b.guest.current;
        let (threads, mem) = (&mut b.guest.threads, &mut b.win32_memory);
        let c = &mut threads[i].cpu;
        let mut bus = MemBus(mem);
        for &a in args.iter().rev() {
            c.push(&mut bus, a).map_err(|f| anyhow::anyhow!("guest stack fault {f:?}"))?;
        }
        c.push(&mut bus, sentinel).map_err(|f| anyhow::anyhow!("guest stack fault {f:?}"))?;
        for &(r, v) in regs {
            c.regs[r] = v;
        }
        c.eip = address;
        run_until(vm, sentinel)
    })();
    state(vm)?.guest.depth -= 1;
    let result = match result {
        Ok(r) => r,
        Err(e) if e.is::<Unwind>() => return Err(e),
        Err(e) => {
            // A host error abandons the guest frames of this call: the caller
            // keeps its registers and exception-frame chain.
            let teb = saved.fs_base;
            *cpu(vm)? = saved;
            if let Some(h) = chain_head {
                let _ = write_u32(vm, teb, h);
            }
            return Err(e);
        }
    };
    // A handler that resumed this level's code from a nested call returns
    // through this level's sentinel: an ordinary return here.
    let result = match result {
        Return::Unwound(s) if s == sentinel => Return::Value(cpu(vm)?.regs[EAX]),
        r => r,
    };
    match result {
        Return::Value(v) => {
            // The caller's frame continues with its own registers.
            let fpu = cpu(vm)?.fpu.clone();
            *cpu(vm)? = saved;
            cpu(vm)?.fpu = fpu;
            Ok(Return::Value(v))
        }
        unwound => Ok(unwound),
    }
}

/// Call guest code and require an ordinary return.
pub(in crate::bridge) fn call(vm: &mut Vm, address: u32, args: &[u32]) -> Result<u32> {
    match call_regs(vm, address, args, &[])? {
        Return::Value(v) => Ok(v),
        Return::Unwound(s) => Err(Unwind(s).into()),
    }
}

/// Propagates a guest unwind through host code to the owning call level.
#[derive(Debug)]
pub(in crate::bridge) struct Unwind(pub u32);
impl std::fmt::Display for Unwind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "guest unwind to {:#x}", self.0)
    }
}
impl std::error::Error for Unwind {}

/// Run guest code from Ruby (`CallWindowProcA` with machine code, or any
/// guest address): Ruby strings are copied into guest memory for the call
/// and copied back afterwards, as their bytes would be shared on Windows.
pub(in crate::bridge) fn call_from_ruby(vm: &mut Vm, address: Value, args: &[Value]) -> Result<u32> {
    init(vm)?;
    let mut copies = Vec::new();
    let mut place = |vm: &mut Vm, v: Value| -> Result<u32> {
        if let Some(bytes) = vm.str_bytes(v).map(<[u8]>::to_vec) {
            let size = (bytes.len() as u32 + 1).max(1);
            let mem = &mut state(vm)?.win32_memory;
            let a = mem.alloc(0, size, 0x3000, 0x40).map_err(|e| anyhow::anyhow!("guest copy ({e})"))?;
            mem.write(a, &bytes).map_err(|e| anyhow::anyhow!("guest copy ({e})"))?;
            copies.push((v, a, bytes.len()));
            Ok(a)
        } else {
            Ok(dword(v).unwrap_or(0))
        }
    };
    let entry = place(vm, address)?;
    let mut words = Vec::new();
    for &a in args {
        words.push(place(vm, a)?);
    }
    let result = call(vm, entry, &words);
    for (v, a, n) in copies {
        let mut bytes = vec![0u8; n];
        let mem = &mut state(vm)?.win32_memory;
        let _ = mem.read(a, &mut bytes);
        let _ = mem.free(a, 0, 0x8000);
        if let Some(obj) = v.obj()
            && let crysirror_ruby::object::ObjKind::String(s) = &mut vm.heap.get_mut(obj).kind
        {
            let len = s.len().min(n);
            s[..len].copy_from_slice(&bytes[..len]);
        }
    }
    result
}

/// Exports with the C calling convention (the caller removes arguments).
fn cdecl(file: &str, name: &str) -> bool {
    matches!(file, "ucrtbase.dll" | "vcruntime140.dll") || name.starts_with("wsprintf")
}

/// Handle a trap at an import thunk. Returns Some when control leaves the
/// current call level.
fn import(vm: &mut Vm, eip: u32) -> Result<Option<Return>> {
    let found = state(vm)?.kernel.process().export_of(eip);
    let Some((file, shim)) = found else {
        if let Some((dll, symbol)) = state(vm)?.kernel.process_mut().unresolved_import(eip) {
            bail!("guest code called {dll}!{symbol}, which no built-in DLL implements");
        }
        if let Some(r) = super::com::call(vm, eip)? {
            return Ok(Some(r));
        }
        return Ok(None);
    };
    let name = shim.name;
    if std::env::var_os("CRYSIRROR_GUEST_TRACE").is_some() {
        let c = cpu(vm)?;
        log::info!(target: "crysirror_rgss::guest", "import {file}!{name} esp={:#x} eip={eip:#x}", c.regs[ESP]);
    }
    let fixed = shim.arguments.trim_end_matches('*').len();
    let count = if shim.arguments.ends_with('*') { 32 } else { fixed };
    let mut words = Vec::with_capacity(count);
    {
        let b = state(vm)?;
        let i = b.guest.current;
        let (threads, mem) = (&mut b.guest.threads, &mut b.win32_memory);
        let c = &threads[i].cpu;
        for k in 0..count as u32 {
            words.push(c.stack(&mut MemBus(mem), 4 + k * 4).unwrap_or(0));
        }
    }
    // Calls with special stack, register or control-flow effects.
    if let Some(done) = special(vm, file, name, &words)? {
        return Ok(done);
    }
    // A non-main thread yields instead of blocking the session.
    if state(vm)?.guest.current != 0 && let Some(block) = thread_block(vm, name, &words)? {
        let g = &mut state(vm)?.guest;
        let i = g.current;
        g.threads[i].block = block;
        return Ok(Some(Return::Value(0)));
    }
    let args: Vec<Value> = words.iter().map(|&w| Value::Int(i64::from(w))).collect();
    let result = match route::call_export(vm, file, name, &args) {
        Ok(v) => v,
        Err(e) => match e.downcast::<Unwind>() {
            Ok(Unwind(s)) => return Ok(Some(Return::Unwound(s))),
            Err(e) => return Err(e),
        },
    };
    finish(vm, result, if cdecl(file, name) { 0 } else { fixed as u32 * 4 })?;
    Ok(None)
}

/// Return from an import: pop the return address and stdcall arguments.
fn finish(vm: &mut Vm, eax: u32, pop: u32) -> Result<()> {
    let b = state(vm)?;
    let i = b.guest.current;
    let (threads, mem) = (&mut b.guest.threads, &mut b.win32_memory);
    let c = &mut threads[i].cpu;
    let ret = c.pop(&mut MemBus(mem)).map_err(|f| anyhow::anyhow!("guest stack fault {f:?}"))?;
    c.regs[ESP] = c.regs[ESP].wrapping_add(pop);
    c.regs[EAX] = eax;
    c.eip = ret;
    Ok(())
}

fn read_u32(vm: &mut Vm, a: u32) -> Result<u32> {
    let mut b = [0u8; 4];
    state(vm)?.win32_memory.read(a, &mut b).map_err(|e| anyhow::anyhow!("guest read {a:#x} ({e})"))?;
    Ok(u32::from_le_bytes(b))
}
fn write_u32(vm: &mut Vm, a: u32, v: u32) -> Result<()> {
    state(vm)?.win32_memory.write(a, &v.to_le_bytes()).map_err(|e| anyhow::anyhow!("guest write {a:#x} ({e})"))
}
fn double_arg(w: &[u32], i: usize) -> f64 {
    f64::from_bits(u64::from(w[i + 1]) << 32 | u64::from(w[i]))
}

fn special(vm: &mut Vm, file: &str, name: &str, w: &[u32]) -> Result<Option<Option<Return>>> {
    match name {
        "cos" | "sin" | "sqrt" | "floor" => {
            let x = double_arg(w, 0);
            let r = match name {
                "cos" => x.cos(),
                "sin" => x.sin(),
                "sqrt" => x.sqrt(),
                _ => x.floor(),
            };
            cpu(vm)?.fpu.push(r);
            finish(vm, 0, 0)?;
            Ok(Some(None))
        }
        "_time64" | "BASS_ChannelGetPosition" => {
            let args: Vec<Value> = w.iter().map(|&x| Value::Int(i64::from(x))).collect();
            let lo = route::call_export(vm, file, name, &args)?;
            let hi = if name == "_time64" {
                (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) >> 32) as u32
            } else if lo == u32::MAX { u32::MAX } else { 0 };
            cpu(vm)?.regs[EDX] = hi;
            finish(vm, lo, if name == "_time64" { 0 } else { 8 })?;
            Ok(Some(None))
        }
        "_EH_prolog" => {
            // push -1; push eax; push fs:[0]; mov fs:[0], esp; replace the
            // return address at [esp+0xc] with EBP; lea ebp, [esp+0xc]; and
            // return to the caller of _EH_prolog.
            let b = state(vm)?;
            let i = b.guest.current;
            let (threads, mem) = (&mut b.guest.threads, &mut b.win32_memory);
            let c = &mut threads[i].cpu;
            let mut bus = MemBus(mem);
            let err = |f: Fault| anyhow::anyhow!("_EH_prolog stack {f:?}");
            let ret = c.stack(&mut bus, 0).map_err(err)?;
            let mut head = [0u8; 4];
            bus.read(c.fs_base, &mut head).map_err(|_| anyhow::anyhow!("TEB"))?;
            let eax = c.regs[EAX];
            c.push(&mut bus, u32::MAX).map_err(err)?;
            c.push(&mut bus, eax).map_err(err)?;
            c.push(&mut bus, u32::from_le_bytes(head)).map_err(err)?;
            let frame = c.regs[ESP];
            bus.write(c.fs_base, &frame.to_le_bytes()).map_err(|_| anyhow::anyhow!("TEB"))?;
            bus.write(frame + 0xc, &c.regs[EBP].to_le_bytes()).map_err(|_| anyhow::anyhow!("stack"))?;
            c.regs[EBP] = frame + 0xc;
            c.eip = ret;
            Ok(Some(None))
        }
        "_except_handler3" | "__CxxFrameHandler" => {
            // Reached through a guest stub (`mov eax, FuncInfo; jmp`) or a
            // direct call: (record, frame, context, dispatcher) on the stack.
            let (rec, frame, ctx) = (w[0], w[1], w[2]);
            let unwinding = read_u32(vm, rec + 4)? & 6 != 0;
            let verdict = if name == "_except_handler3" {
                super::eh::except_handler3(vm, rec, frame, ctx, unwinding)?
            } else {
                super::eh::cxx_frame_handler(vm, rec, frame, ctx, unwinding)?
            };
            match verdict {
                Verdict::Continue => finish(vm, 0, 0)?,
                Verdict::Search => finish(vm, 1, 0)?,
                Verdict::Resumed => {}
                Verdict::Left(r) => return Ok(Some(Some(r))),
            }
            Ok(Some(None))
        }
        "_XcptFilter" => {
            finish(vm, 0, 0)?;
            Ok(Some(None))
        }
        "RaiseException" => {
            let (code, flags, n, ptr) = (w[0], w[1], w[2].min(15), w[3]);
            let mut info = Vec::new();
            for k in 0..n {
                info.push(read_u32(vm, ptr + k * 4).unwrap_or(0));
            }
            // The exception address is the instruction after the call.
            let ret = stack_word(vm, 0)?;
            finish(vm, 0, 16)?;
            let fault = Fault { code, eip: ret, info: [0, 0] };
            let r = dispatch_exception(vm, fault, Some((flags & 1, info)))?;
            Ok(Some(r))
        }
        "_CxxThrowException" => {
            let ret = stack_word(vm, 0)?;
            finish(vm, 0, 0)?;
            let fault = Fault { code: 0xe06d_7363, eip: ret, info: [0, 0] };
            let r = dispatch_exception(vm, fault, Some((1, vec![0x1993_0520, w[0], w[1]])))?;
            Ok(Some(r))
        }
        "RtlUnwind" => {
            let (target, target_ip, record, value) = (w[0], w[1], w[2], w[3]);
            if let Some(r) = rtl_unwind(vm, target, record)? {
                return Ok(Some(Some(r)));
            }
            finish(vm, value, 16)?;
            if target_ip != 0 {
                cpu(vm)?.eip = target_ip;
            }
            Ok(Some(None))
        }
        "_initterm" | "_initterm_e" => {
            let (start, end) = (w[0], w[1]);
            let mut p = start;
            let mut result = 0;
            while p < end {
                let f = read_u32(vm, p)?;
                if f != 0 {
                    let r = call(vm, f, &[])?;
                    if name == "_initterm_e" && r != 0 {
                        result = r;
                        break;
                    }
                }
                p += 4;
            }
            finish(vm, result, 0)?;
            Ok(Some(None))
        }
        "exit" | "_cexit" => {
            let handlers = std::mem::take(state(vm)?.win32_crt.exits_mut());
            for f in handlers.into_iter().rev() {
                call(vm, f, &[])?;
            }
            if name == "_cexit" {
                finish(vm, 0, 0)?;
                return Ok(Some(None));
            }
            kernel::exit_process(vm, w[0])?;
            unreachable!()
        }
        "CreateThread" => {
            let (start, param, flags, tid_ptr) = (w[2], w[3], w[4], w[5]);
            let h = create_thread(vm, start, param, flags & 4 != 0)?;
            let id = state(vm)?.guest.threads.last().map(|t| t.id).unwrap_or(0);
            if tid_ptr != 0 {
                write_u32(vm, tid_ptr, id)?;
            }
            finish(vm, h, 24)?;
            Ok(Some(None))
        }
        "ExitThread" if state(vm)?.guest.current != 0 => {
            super::native::thread_notify(vm, false)?;
            end_thread(vm, w[0])?;
            Ok(Some(Some(Return::Value(0))))
        }
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------- threads

const THREAD_RETURN: u32 = SENTINEL_END - 16;

pub(in crate::bridge) fn create_thread(vm: &mut Vm, start: u32, param: u32, suspended: bool) -> Result<u32> {
    init(vm)?;
    let n = state(vm)?.guest.threads.len() as u32;
    let mut t = new_thread(vm, process::THREAD_ID + 4 * n)?;
    {
        let mem = &mut state(vm)?.win32_memory;
        let mut bus = MemBus(mem);
        t.cpu.push(&mut bus, param).map_err(|f| anyhow::anyhow!("{f:?}"))?;
        t.cpu.push(&mut bus, THREAD_RETURN).map_err(|f| anyhow::anyhow!("{f:?}"))?;
    }
    t.cpu.eip = start;
    t.suspended = u32::from(suspended);
    let h = t.handle;
    state(vm)?.guest.threads.push(t);
    Ok(h)
}

fn end_thread(vm: &mut Vm, code: u32) -> Result<()> {
    let i = state(vm)?.guest.current;
    end_thread_at(vm, i, code)
}

/// TerminateThread of another guest thread: it stops where it is, without
/// unwinding. None when the handle names no guest thread.
pub(in crate::bridge) fn terminate_thread(vm: &mut Vm, h: u32, code: u32) -> Result<Option<()>> {
    let g = &state(vm)?.guest;
    let Some(i) = g.threads.iter().position(|t| t.handle == h) else { return Ok(None) };
    ensure!(i != 0 && i != g.current, "TerminateThread of the running thread");
    if g.threads[i].block != Block::Done {
        end_thread_at(vm, i, code)?;
    }
    Ok(Some(()))
}

fn end_thread_at(vm: &mut Vm, i: usize, code: u32) -> Result<()> {
    let g = &mut state(vm)?.guest;
    g.threads[i].block = Block::Done;
    g.threads[i].exit = code;
    let h = g.threads[i].handle;
    let _ = state(vm)?.win32_events.set(h);
    let id = state(vm)?.guest.threads[i].id;
    state(vm)?.tls.detach_thread(id);
    Ok(())
}

/// Blocking imports of a non-main thread: decide whether it must yield.
fn thread_block(vm: &mut Vm, name: &str, w: &[u32]) -> Result<Option<Block>> {
    Ok(match name {
        "Sleep" | "SleepEx" => {
            let ms = w[0];
            let r = stack_word(vm, 0)?;
            let _ = r;
            finish(vm, 0, if name == "Sleep" { 4 } else { 8 })?;
            Some(Block::Sleep(Instant::now() + Duration::from_millis(u64::from(ms.min(0x7fff_ffff)))))
        }
        "WaitForSingleObject" | "WaitForMultipleObjects" => {
            let handles: Vec<u32> = if name == "WaitForSingleObject" {
                vec![w[0]]
            } else {
                (0..w[0].min(64)).map(|k| read_u32(vm, w[1] + k * 4).unwrap_or(0)).collect()
            };
            let all = name == "WaitForMultipleObjects" && w[2] != 0;
            let timeout = if name == "WaitForSingleObject" { w[1] } else { w[3] };
            match state(vm)?.win32_events.wait(&handles, all, 0) {
                Ok(crysirror_win32::events::WaitStart::Ready(n)) if n != crysirror_win32::events::TIMEOUT || timeout == 0 => {
                    finish(vm, n, if name == "WaitForSingleObject" { 8 } else { 16 })?;
                    Some(Block::Running)
                }
                Err(_) => None,
                _ => Some(Block::Retry),
            }
        }
        "GetMessageA" | "GetMessageW" | "WaitMessage" => Some(Block::Retry),
        _ => None,
    })
}

/// Give runnable guest threads a time slice (main thread waits and frames).
pub(in crate::bridge) fn run_threads(vm: &mut Vm) -> Result<()> {
    if !state(vm)?.guest.ready || state(vm)?.guest.threads.len() < 2 || state(vm)?.guest.scheduling {
        return Ok(());
    }
    state(vm)?.guest.scheduling = true;
    let result = (|| -> Result<()> {
        let count = state(vm)?.guest.threads.len();
        for i in 1..count {
            let t = &state(vm)?.guest.threads[i];
            if t.suspended > 0 || t.block == Block::Done {
                continue;
            }
            if let Block::Sleep(until) = t.block {
                if Instant::now() < until {
                    continue;
                }
            }
            let previous = state(vm)?.guest.current;
            state(vm)?.guest.current = i;
            state(vm)?.guest.threads[i].block = Block::Running;
            let r = if std::mem::take(&mut state(vm)?.guest.threads[i].attach_pending) {
                super::native::thread_notify(vm, true).and_then(|_| run_thread_slice(vm))
            } else {
                run_thread_slice(vm)
            };
            state(vm)?.guest.current = previous;
            r?;
        }
        Ok(())
    })();
    state(vm)?.guest.scheduling = false;
    result
}

fn run_thread_slice(vm: &mut Vm) -> Result<()> {
    for _ in 0..64 {
        let stop = {
            let b = state(vm)?;
            let i = b.guest.current;
            let (threads, mem) = (&mut b.guest.threads, &mut b.win32_memory);
            threads[i].cpu.run(&mut MemBus(mem), SLICE, &is_trap)
        };
        match stop {
            Stop::Trap(THREAD_RETURN) => {
                let code = cpu(vm)?.regs[EAX];
                super::native::thread_notify(vm, false)?;
                end_thread(vm, code)?;
                return Ok(());
            }
            Stop::Trap(e) if (SENTINEL_BASE..SENTINEL_END).contains(&e) => bail!("guest thread returned to {e:#x}"),
            Stop::Trap(e) => {
                import(vm, e)?;
                let g = &state(vm)?.guest;
                if g.threads[g.current].block != Block::Running {
                    return Ok(());
                }
            }
            Stop::Budget => return Ok(()),
            Stop::Fault(f) => {
                dispatch_exception(vm, f, None)?;
            }
        }
    }
    Ok(())
}

/// Thread queries for KERNEL32: (exists, exit code) by handle.
pub(in crate::bridge) fn thread_by_handle(vm: &mut Vm, h: u32) -> Option<usize> {
    state(vm).ok()?.guest.threads.iter().position(|t| t.handle == h)
}
pub(in crate::bridge) fn thread_exit_code(vm: &mut Vm, h: u32) -> Option<u32> {
    let i = thread_by_handle(vm, h)?;
    Some(state(vm).ok()?.guest.threads[i].exit)
}
pub(in crate::bridge) fn resume_thread(vm: &mut Vm, h: u32) -> Option<u32> {
    let i = thread_by_handle(vm, h)?;
    let t = &mut state(vm).ok()?.guest.threads[i];
    let previous = t.suspended;
    t.suspended = t.suspended.saturating_sub(1);
    Some(previous)
}

// -------------------------------------------------------- exceptions (SEH)

const CONTEXT_SIZE: u32 = 716;
const RECORD_SIZE: u32 = 80;

fn context_bytes(c: &Cpu) -> Vec<u8> {
    let mut b = vec![0u8; CONTEXT_SIZE as usize];
    b[..4].copy_from_slice(&0x0001_003fu32.to_le_bytes());
    b[28..30].copy_from_slice(&c.fpu.control.to_le_bytes());
    b[32..34].copy_from_slice(&c.fpu.status_word().to_le_bytes());
    for (k, off) in [(7usize, 156), (6, 160), (3, 164), (2, 168), (1, 172), (0, 176), (5, 180)] {
        b[off..off + 4].copy_from_slice(&c.regs[k].to_le_bytes());
    }
    b[140..144].copy_from_slice(&0u32.to_le_bytes());
    b[144..148].copy_from_slice(&0x3bu32.to_le_bytes());
    b[148..152].copy_from_slice(&0x23u32.to_le_bytes());
    b[152..156].copy_from_slice(&0x23u32.to_le_bytes());
    b[184..188].copy_from_slice(&c.eip.to_le_bytes());
    b[188..192].copy_from_slice(&0x1bu32.to_le_bytes());
    b[192..196].copy_from_slice(&c.eflags.to_le_bytes());
    b[196..200].copy_from_slice(&c.regs[ESP].to_le_bytes());
    b[200..204].copy_from_slice(&0x23u32.to_le_bytes());
    b
}
fn load_context(vm: &mut Vm, ctx: u32) -> Result<()> {
    let mut b = vec![0u8; CONTEXT_SIZE as usize];
    state(vm)?.win32_memory.read(ctx, &mut b).map_err(|e| anyhow::anyhow!("CONTEXT ({e})"))?;
    let w = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let c = cpu(vm)?;
    for (k, off) in [(7usize, 156), (6, 160), (3, 164), (2, 168), (1, 172), (0, 176), (5, 180)] {
        c.regs[k] = w(off);
    }
    c.eip = w(184);
    c.eflags = w(192) & 0x0024_7fd5 | 2;
    c.regs[ESP] = w(196);
    c.fpu.control = u16::from_le_bytes([b[28], b[29]]);
    Ok(())
}

/// Dispatch a guest exception through vectored handlers, the FS:[0] SEH
/// chain and the unhandled-exception filter. Returns Some when control
/// leaves the current call level; None resumes the current thread.
fn dispatch_exception(vm: &mut Vm, f: Fault, raised: Option<(u32, Vec<u32>)>) -> Result<Option<Return>> {
    let (flags, info) = match &raised {
        Some((fl, info)) => (*fl, info.clone()),
        None => (0, if f.code == status::ACCESS_VIOLATION { vec![f.info[0] & 1, f.info[1]] } else { vec![] }),
    };
    if std::env::var_os("CRYSIRROR_GUEST_TRACE").is_some() {
        let c = cpu(vm)?;
        log::info!(target: "crysirror_rgss::guest", "fault {f:x?} regs={:x?} eflags={:#x} fpu top={} empty={:#x}", c.regs, c.eflags, c.fpu.top, c.fpu.empty);
    }
    if f.code == status::ACCESS_VIOLATION && f.info[0] == 8 && is_trap(f.info[1]) {
        bail!("guest code jumped to host address {:#010x}", f.info[1]);
    }
    // Lay out CONTEXT, EXCEPTION_RECORD and EXCEPTION_POINTERS below ESP.
    let c = cpu(vm)?.clone();
    let mut sp = c.regs[ESP].wrapping_sub(0x200);
    let ctx = sp.wrapping_sub(CONTEXT_SIZE) & !3;
    let rec = ctx - RECORD_SIZE;
    let ptrs = rec - 8;
    sp = ptrs - 16;
    let mut context = context_bytes(&c);
    if raised.is_none() {
        context[184..188].copy_from_slice(&f.eip.to_le_bytes());
    }
    let mut record = vec![0u8; RECORD_SIZE as usize];
    record[..4].copy_from_slice(&f.code.to_le_bytes());
    record[4..8].copy_from_slice(&flags.to_le_bytes());
    record[12..16].copy_from_slice(&f.eip.to_le_bytes());
    record[16..20].copy_from_slice(&(info.len() as u32).to_le_bytes());
    for (k, v) in info.iter().enumerate().take(15) {
        record[20 + k * 4..24 + k * 4].copy_from_slice(&v.to_le_bytes());
    }
    {
        let mem = &mut state(vm)?.win32_memory;
        mem.write(ctx, &context).map_err(|e| anyhow::anyhow!("exception stack ({e})"))?;
        mem.write(rec, &record).map_err(|e| anyhow::anyhow!("exception stack ({e})"))?;
        mem.write(ptrs, &[rec.to_le_bytes(), ctx.to_le_bytes()].concat()).map_err(|e| anyhow::anyhow!("exception stack ({e})"))?;
    }
    cpu(vm)?.regs[ESP] = sp;
    // 1. Vectored handlers.
    let vectored: Vec<u32> = state(vm)?.kernel.process().vectored().iter().map(|v| v.1).collect();
    for handler in vectored {
        match call_regs(vm, handler, &[ptrs], &[])? {
            Return::Value(0xffff_ffff) => {
                load_context(vm, ctx)?;
                return Ok(None);
            }
            Return::Value(_) => {}
            unwound => return Ok(Some(unwound)),
        }
    }
    // 2. The frame-based SEH chain.
    let teb = cpu(vm)?.fs_base;
    let mut frame = read_u32(vm, teb)?;
    let mut guard = 0;
    while frame != u32::MAX && frame != 0 && guard < 4096 {
        guard += 1;
        let handler = read_u32(vm, frame + 4)?;
        let verdict = frame_handler(vm, handler, rec, frame, ctx, false)?;
        match verdict {
            Verdict::Continue => {
                if flags & 1 != 0 {
                    bail!("guest handler continued a noncontinuable exception {:#010x}", f.code);
                }
                load_context(vm, ctx)?;
                return Ok(None);
            }
            Verdict::Search => frame = read_u32(vm, frame)?,
            Verdict::Resumed => return Ok(None),
            Verdict::Left(r) => return Ok(Some(r)),
        }
    }
    // 3. The unhandled-exception filter.
    let filter = state(vm)?.kernel.process().exception_filter;
    if filter != 0 {
        match call_regs(vm, filter, &[ptrs], &[])? {
            Return::Value(0xffff_ffff) => {
                load_context(vm, ctx)?;
                return Ok(None);
            }
            Return::Value(1) => {
                kernel::exit_process(vm, f.code)?;
            }
            Return::Value(_) => {}
            unwound => return Ok(Some(unwound)),
        }
    }
    bail!("unhandled guest exception {:#010x} at {:#010x} (info {:x?})", f.code, f.eip, info)
}

pub(in crate::bridge) enum Verdict {
    Continue,
    Search,
    /// A native handler transferred control within the current call level.
    Resumed,
    Left(Return),
}

/// Call one SEH frame handler: the CRT handlers are native, others are
/// guest code with the cdecl `(record, frame, context, dispatcher)` ABI.
fn frame_handler(vm: &mut Vm, handler: u32, rec: u32, frame: u32, ctx: u32, unwinding: bool) -> Result<Verdict> {
    let native = state(vm)?.kernel.process().export_of(handler).map(|(_, s)| s.name);
    match native {
        Some("_except_handler3") => return super::eh::except_handler3(vm, rec, frame, ctx, unwinding),
        Some("__CxxFrameHandler") => return super::eh::cxx_frame_handler(vm, rec, frame, ctx, unwinding),
        _ => {}
    }
    match call_regs(vm, handler, &[rec, frame, ctx, 0], &[])? {
        Return::Value(0) => Ok(Verdict::Continue),
        Return::Value(_) => Ok(Verdict::Search),
        unwound => Ok(Verdict::Left(unwound)),
    }
}

/// RtlUnwind: call handlers of frames above `target` with
/// EXCEPTION_UNWINDING and pop them from the chain.
pub(in crate::bridge) fn rtl_unwind(vm: &mut Vm, target: u32, record: u32) -> Result<Option<Return>> {
    let teb = cpu(vm)?.fs_base;
    let ctx_sp = cpu(vm)?.regs[ESP].wrapping_sub(0x400);
    let ctx = ctx_sp.wrapping_sub(CONTEXT_SIZE) & !3;
    let rec = if record != 0 { record } else { ctx - RECORD_SIZE };
    let context = context_bytes(&cpu(vm)?.clone());
    state(vm)?.win32_memory.write(ctx, &context).map_err(|e| anyhow::anyhow!("unwind ({e})"))?;
    if record == 0 {
        let mut r = vec![0u8; RECORD_SIZE as usize];
        r[..4].copy_from_slice(&0xc000_0027u32.to_le_bytes()); // STATUS_UNWIND
        state(vm)?.win32_memory.write(rec, &r).map_err(|e| anyhow::anyhow!("unwind ({e})"))?;
    }
    let flags = read_u32(vm, rec + 4)? | 2 | if target == 0 { 4 } else { 0 };
    write_u32(vm, rec + 4, flags)?;
    let saved_esp = cpu(vm)?.regs[ESP];
    cpu(vm)?.regs[ESP] = rec - 16;
    let mut frame = read_u32(vm, teb)?;
    let mut guard = 0;
    while frame != u32::MAX && frame != target && frame != 0 && guard < 4096 {
        guard += 1;
        let handler = read_u32(vm, frame + 4)?;
        if let Verdict::Left(r) = frame_handler(vm, handler, rec, frame, ctx, true)? {
            return Ok(Some(r));
        }
        frame = read_u32(vm, frame)?;
        write_u32(vm, teb, frame)?;
    }
    cpu(vm)?.regs[ESP] = saved_esp;
    write_u32(vm, rec + 4, flags & !6)?;
    Ok(None)
}

/// Transfer control within the current thread (SEH handler resumption).
pub(in crate::bridge) fn resume_at(vm: &mut Vm, eip: u32, esp: u32, ebp: u32) -> Result<()> {
    let c = cpu(vm)?;
    c.eip = eip;
    c.regs[ESP] = esp;
    c.regs[EBP] = ebp;
    Ok(())
}

/// Guest code calling helpers for EH funclets.
pub(in crate::bridge) fn call_with_ebp(vm: &mut Vm, address: u32, ebp: u32) -> Result<Return> {
    call_regs(vm, address, &[], &[(EBP, ebp)])
}
pub(in crate::bridge) fn read(vm: &mut Vm, a: u32) -> Result<u32> {
    read_u32(vm, a)
}
pub(in crate::bridge) fn write(vm: &mut Vm, a: u32, v: u32) -> Result<()> {
    write_u32(vm, a, v)
}
pub(in crate::bridge) fn eax(vm: &mut Vm) -> Result<u32> {
    Ok(cpu(vm)?.regs[EAX])
}
pub(in crate::bridge) fn fpu_push(vm: &mut Vm, v: f64) -> Result<()> {
    cpu(vm)?.fpu.push(v);
    Ok(())
}

pub(in crate::bridge) fn esp(vm: &mut Vm) -> Result<u32> {
    Ok(cpu(vm)?.regs[ESP])
}
/// Return from a trapped call popping `pop` bytes of arguments.
pub(in crate::bridge) fn finish_call(vm: &mut Vm, eax: u32, pop: u32) -> Result<()> {
    finish(vm, eax, pop)
}
/// Whether guest execution has been set up for this process.
pub(in crate::bridge) fn active(vm: &mut Vm) -> bool {
    state(vm).is_ok_and(|b| b.guest.ready)
}

fn stack_word(vm: &mut Vm, offset: u32) -> Result<u32> {
    let b = state(vm)?;
    let i = b.guest.current;
    let (threads, mem) = (&mut b.guest.threads, &mut b.win32_memory);
    Ok(threads[i].cpu.stack(&mut MemBus(mem), offset).unwrap_or(0))
}
