// SPDX-License-Identifier: MPL-2.0
//! DDEML within the guest process: instances with their callbacks, string
//! handles, data handles, conversations between a client instance and a
//! server instance that registered the service, transactions (request,
//! poke, execute, advise loops) and conversation lists. There is no other
//! DDE application in the session, so only servers of this process answer.
//! Asynchronous transactions complete before DdeClientTransaction returns
//! and report XTYP_XACT_COMPLETE to the client callback.
use super::{
    kernel::{encode, guest_alloc, put32, text},
    memory::{read_bytes, store},
    null, state,
};
use anyhow::Result;
use crysirror_ruby::{Value, Vm};
use std::collections::BTreeMap;

pub(super) const EXPORTS: &[&str] = &[
    "DdeInitializeA", "DdeInitializeW", "DdeUninitialize", "DdeGetLastError", "DdeCreateStringHandleA",
    "DdeCreateStringHandleW", "DdeFreeStringHandle", "DdeKeepStringHandle", "DdeQueryStringA", "DdeQueryStringW",
    "DdeCmpStringHandles", "DdeCreateDataHandle", "DdeAddData", "DdeAccessData", "DdeUnaccessData", "DdeGetData",
    "DdeFreeDataHandle", "DdeNameService", "DdeConnect", "DdeConnectList", "DdeQueryNextServer", "DdeDisconnect",
    "DdeDisconnectList", "DdeReconnect", "DdeClientTransaction", "DdeAbandonTransaction", "DdePostAdvise",
    "DdeQueryConvInfo", "DdeSetUserHandle", "DdeEnableCallback", "DdeImpersonateClient", "DdeGetQualityOfService",
    "DdeSetQualityOfService",
];

const XTYP_ADVDATA: u32 = 0x4010;
const XTYP_ADVREQ: u32 = 0x2022;
const XTYP_ADVSTART: u32 = 0x1030;
const XTYP_ADVSTOP: u32 = 0x8040;
const XTYP_EXECUTE: u32 = 0x4050;
const XTYP_CONNECT: u32 = 0x1062;
const XTYP_CONNECT_CONFIRM: u32 = 0x8072;
const XTYP_XACT_COMPLETE: u32 = 0x8080;
const XTYP_POKE: u32 = 0x4090;
const XTYP_REGISTER: u32 = 0x80a2;
const XTYP_REQUEST: u32 = 0x20b0;
const XTYP_DISCONNECT: u32 = 0x80c2;
const XTYP_UNREGISTER: u32 = 0x80d2;

const DMLERR_DLL_NOT_INITIALIZED: u32 = 0x4003;
const DMLERR_DLL_USAGE: u32 = 0x4004;
const DMLERR_INVALIDPARAMETER: u32 = 0x4006;
const DMLERR_NOTPROCESSED: u32 = 0x4009;
const DMLERR_NO_CONV_ESTABLISHED: u32 = 0x400a;

const DDE_FACK: u32 = 0x8000;

struct Instance {
    callback: u32,
    flags: u32,
    services: Vec<u32>,
    filter_inits: bool,
    last_error: u32,
    enabled: bool,
}

#[derive(Clone)]
struct Conv {
    inst: u32,
    partner: u32,
    service: u32,
    topic: u32,
    client: bool,
    user: u32,
    /// Advise links: (item, format, XTYPF_* flags)
    links: Vec<(u32, u32, u32)>,
    list: u32,
    connected: bool,
}

struct Data {
    ptr: u32,
    len: u32,
    format: u32,
    item: u32,
}

#[derive(Default)]
pub(in crate::bridge) struct Ddeml {
    instances: BTreeMap<u32, Instance>,
    strings: BTreeMap<u32, (String, u32)>,
    data: BTreeMap<u32, Data>,
    convs: BTreeMap<u32, Conv>,
    lists: BTreeMap<u32, Vec<u32>>,
    next: u32,
    next_string: u32,
}

impl Ddeml {
    fn handle(&mut self, base: u32) -> u32 {
        self.next += 1;
        base | (self.next & 0xffff) << 2
    }
    fn string(&self, h: u32) -> Option<&str> {
        self.strings.get(&h).map(|s| s.0.as_str())
    }
    fn intern(&mut self, s: &str) -> u32 {
        if let Some((&h, e)) = self.strings.iter_mut().find(|(_, e)| e.0.eq_ignore_ascii_case(s)) {
            e.1 += 1;
            return h;
        }
        self.next_string += 1;
        let h = 0xc000 + self.next_string;
        self.strings.insert(h, (s.into(), 1));
        h
    }
}

fn dde(vm: &mut Vm) -> Result<&mut Ddeml> {
    Ok(&mut state(vm)?.win32_ui.dde)
}

/// Call an instance's DDE callback (8 arguments).
fn callback(vm: &mut Vm, inst: u32, kind: u32, fmt: u32, conv: u32, hsz1: u32, hsz2: u32, data: u32, d1: u32, d2: u32) -> Result<u32> {
    let Some(cb) = dde(vm)?.instances.get(&inst).filter(|i| i.enabled).map(|i| i.callback) else { return Ok(0) };
    if cb == 0 {
        return Ok(0);
    }
    super::guest::call(vm, cb, &[kind, fmt, conv, hsz1, hsz2, data, d1, d2])
}

/// The CBF_* filter flag that rejects a transaction type.
fn filtered(flags: u32, kind: u32) -> bool {
    let bit = match kind {
        XTYP_CONNECT => 0x2000,
        XTYP_ADVSTART | XTYP_ADVSTOP => 0x4000,
        XTYP_EXECUTE => 0x8000,
        XTYP_POKE => 0x1_0000,
        XTYP_REQUEST => 0x2_0000,
        XTYP_CONNECT_CONFIRM => 0x4_0000,
        XTYP_REGISTER => 0x8_0000,
        XTYP_UNREGISTER => 0x10_0000,
        XTYP_DISCONNECT => 0x20_0000,
        _ => 0,
    };
    flags & bit != 0
}

fn set_error(vm: &mut Vm, inst: u32, e: u32) -> Result<()> {
    if let Some(i) = dde(vm)?.instances.get_mut(&inst) {
        i.last_error = e;
    }
    Ok(())
}

/// Data bytes of a data handle.
fn data_bytes(vm: &mut Vm, h: u32) -> Result<Option<(Vec<u8>, u32)>> {
    let Some((ptr, len, fmt)) = dde(vm)?.data.get(&h).map(|d| (d.ptr, d.len, d.format)) else { return Ok(None) };
    let mut b = vec![0u8; len as usize];
    state(vm)?.win32_memory.read(ptr, &mut b).map_err(|e| anyhow::anyhow!("DDE data ({e})"))?;
    Ok(Some((b, fmt)))
}
fn new_data(vm: &mut Vm, bytes: &[u8], item: u32, format: u32) -> Result<u32> {
    let ptr = guest_alloc(vm, bytes).map_err(|e| anyhow::anyhow!("DDE data ({e})"))?;
    let d = dde(vm)?;
    let h = d.handle(0x00c0_0000);
    d.data.insert(h, Data { ptr, len: bytes.len() as u32, format, item });
    Ok(h)
}

/// Connect a client instance to every server for (service, topic), or the
/// first one; returns the client conversation handles.
fn connect(vm: &mut Vm, inst: u32, service: u32, topic: u32, all: bool, list: u32) -> Result<Vec<u32>> {
    let servers: Vec<(u32, Vec<u32>, u32)> = dde(vm)?
        .instances
        .iter()
        .filter(|(_, i)| i.flags & 0x10 == 0) // not APPCMD_CLIENTONLY
        .map(|(&h, i)| (h, i.services.clone(), i.flags))
        .collect();
    let mut out = Vec::new();
    for (server, services, flags) in servers {
        if server == inst && flags & 0x1000 != 0 {
            continue; // CBF_FAIL_SELFCONNECTIONS
        }
        let offered: Vec<u32> = if service == 0 { services.clone() } else { services.iter().copied().filter(|&s| s == service).collect() };
        // without filtering a server sees initiations for every service name
        let filter = dde(vm)?.instances.get(&server).is_none_or(|i| i.filter_inits);
        let candidates = if offered.is_empty() && !filter && service != 0 { vec![service] } else { offered };
        for svc in candidates {
            if filtered(flags, XTYP_CONNECT) {
                continue;
            }
            let accepted = callback(vm, server, XTYP_CONNECT, 0, 0, topic, svc, 0, 0, u32::from(server == inst))? != 0;
            if !accepted {
                continue;
            }
            let d = dde(vm)?;
            let (c, s) = (d.handle(0x00d0_0000), d.handle(0x00d0_0000));
            d.convs.insert(c, Conv { inst, partner: s, service: svc, topic, client: true, user: 0, links: Vec::new(), list, connected: true });
            d.convs.insert(s, Conv { inst: server, partner: c, service: svc, topic, client: false, user: 0, links: Vec::new(), list: 0, connected: true });
            if !filtered(flags, XTYP_CONNECT_CONFIRM) {
                callback(vm, server, XTYP_CONNECT_CONFIRM, 0, s, topic, svc, 0, 0, u32::from(server == inst))?;
            }
            out.push(c);
            if !all {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

fn disconnect(vm: &mut Vm, conv: u32) -> Result<bool> {
    let Some(c) = dde(vm)?.convs.remove(&conv) else { return Ok(false) };
    if let Some(p) = dde(vm)?.convs.remove(&c.partner) {
        let flags = dde(vm)?.instances.get(&p.inst).map_or(0, |i| i.flags);
        if !filtered(flags, XTYP_DISCONNECT) {
            callback(vm, p.inst, XTYP_DISCONNECT, 0, c.partner, 0, 0, 0, 0, u32::from(p.inst == c.inst))?;
        }
    }
    Ok(true)
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    let wide = name.ends_with('W');
    let w = |i: usize| args.get(i).and_then(|v| super::dword(*v)).unwrap_or(0);
    let r: u32 = match name {
        "DdeInitializeA" | "DdeInitializeW" => {
            // (pidInst, pfnCallback, afCmd, ulRes)
            let (pinst, cb, flags) = (args[0], w(1), w(2));
            let existing = super::memory::read_fixed::<4>(vm, pinst).map_or(0, u32::from_le_bytes);
            if existing != 0 {
                // reinitializing changes the filter flags
                match dde(vm)?.instances.get_mut(&existing) {
                    Some(i) => {
                        i.flags = flags;
                        0
                    }
                    None => DMLERR_INVALIDPARAMETER,
                }
            } else if cb == 0 && flags & 1 == 0 {
                DMLERR_DLL_USAGE
            } else {
                let d = dde(vm)?;
                let h = d.handle(0x00e0_0000);
                // initiation filtering is on by default (DNS_FILTEROFF turns it off)
                d.instances.insert(h, Instance { callback: cb, flags, services: Vec::new(), filter_inits: true, last_error: 0, enabled: true });
                put32(vm, pinst, h).map_err(|e| anyhow::anyhow!("DdeInitialize ({e})"))?;
                0
            }
        }
        "DdeUninitialize" => {
            let inst = w(0);
            if !dde(vm)?.instances.contains_key(&inst) {
                0
            } else {
                let convs: Vec<u32> = dde(vm)?.convs.iter().filter(|(_, c)| c.inst == inst).map(|(&h, _)| h).collect();
                for c in convs {
                    disconnect(vm, c)?;
                }
                let services = dde(vm)?.instances.get(&inst).map(|i| i.services.clone()).unwrap_or_default();
                notify_services(vm, inst, &services, XTYP_UNREGISTER)?;
                dde(vm)?.instances.remove(&inst);
                1
            }
        }
        "DdeGetLastError" => match dde(vm)?.instances.get_mut(&w(0)) {
            Some(i) => std::mem::take(&mut i.last_error),
            None => DMLERR_DLL_NOT_INITIALIZED,
        },
        "DdeCreateStringHandleA" | "DdeCreateStringHandleW" => {
            let (inst, cp) = (w(0), w(2));
            let unicode = wide || cp == 1200;
            if !dde(vm)?.instances.contains_key(&inst) {
                0
            } else if null(args[1]) {
                0
            } else {
                let s = text(vm, args[1], unicode).unwrap_or_default();
                if s.is_empty() || s.len() > 255 {
                    set_error(vm, inst, DMLERR_INVALIDPARAMETER)?;
                    0
                } else {
                    dde(vm)?.intern(&s)
                }
            }
        }
        "DdeFreeStringHandle" | "DdeKeepStringHandle" => {
            let h = w(1);
            let d = dde(vm)?;
            match d.strings.get_mut(&h) {
                Some(e) if name == "DdeKeepStringHandle" => {
                    e.1 += 1;
                    1
                }
                Some(e) => {
                    e.1 -= 1;
                    if e.1 == 0 {
                        d.strings.remove(&h);
                    }
                    1
                }
                None => 0,
            }
        }
        "DdeQueryStringA" | "DdeQueryStringW" => {
            // (inst, hsz, psz, cchMax, codepage)
            let (h, cap, cp) = (w(1), w(3), w(4));
            let unicode = wide || cp == 1200;
            match dde(vm)?.string(h).map(str::to_owned) {
                Some(s) => {
                    let units = encode(&s, unicode).len() as u32 / if unicode { 2 } else { 1 };
                    if null(args[2]) || cap == 0 {
                        units
                    } else {
                        let width = if unicode { 2 } else { 1 };
                        let mut b = encode(&s, unicode);
                        b.truncate((cap as usize - 1) * width);
                        let n = b.len() / width;
                        b.extend_from_slice(&vec![0; width]);
                        store(vm, args[2], &b);
                        n as u32
                    }
                }
                None => 0,
            }
        }
        "DdeCmpStringHandles" => {
            let (a, b) = (w(0), w(1));
            let d = dde(vm)?;
            let key = |h: u32| d.string(h).map(str::to_lowercase);
            match (key(a), key(b)) {
                _ if a == b => 0,
                (None, _) => u32::MAX,
                (_, None) => 1,
                (Some(x), Some(y)) => match x.cmp(&y) {
                    std::cmp::Ordering::Less => u32::MAX,
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Greater => 1,
                },
            }
        }
        "DdeCreateDataHandle" => {
            // (inst, pSrc, cb, cbOff, hszItem, wFmt, afCmd)
            let (inst, cb, off, item, fmt) = (w(0), w(2), w(3), w(4), w(5));
            if !dde(vm)?.instances.contains_key(&inst) || cb > 16 << 20 {
                0
            } else {
                let mut bytes = vec![0u8; (off + cb) as usize];
                if !null(args[1]) && cb > 0 {
                    let src = read_bytes(vm, args[1], cb as usize).map_err(|e| anyhow::anyhow!("DdeCreateDataHandle ({e})"))?;
                    bytes[off as usize..].copy_from_slice(&src);
                }
                new_data(vm, &bytes, item, fmt)?
            }
        }
        "DdeAddData" => {
            // (hData, pSrc, cb, cbOff)
            let (h, cb, off) = (w(0), w(2), w(3));
            match data_bytes(vm, h)? {
                Some((mut b, fmt)) => {
                    let src = read_bytes(vm, args[1], cb as usize).map_err(|e| anyhow::anyhow!("DdeAddData ({e})"))?;
                    let end = (off + cb) as usize;
                    if b.len() < end {
                        b.resize(end, 0);
                    }
                    b[off as usize..end].copy_from_slice(&src);
                    let item = dde(vm)?.data.get(&h).map_or(0, |d| d.item);
                    let ptr = guest_alloc(vm, &b).map_err(|e| anyhow::anyhow!("DdeAddData ({e})"))?;
                    dde(vm)?.data.insert(h, Data { ptr, len: b.len() as u32, format: fmt, item });
                    h
                }
                None => 0,
            }
        }
        "DdeAccessData" => match dde(vm)?.data.get(&w(0)).map(|d| (d.ptr, d.len)) {
            Some((p, n)) => {
                put32(vm, args[1], n).ok();
                p
            }
            None => 0,
        },
        "DdeUnaccessData" => u32::from(dde(vm)?.data.contains_key(&w(0))),
        "DdeGetData" => {
            // (hData, pDst, cbMax, cbOff)
            let (h, max, off) = (w(0), w(2), w(3));
            match data_bytes(vm, h)? {
                Some((b, _)) if (off as usize) <= b.len() => {
                    let rest = &b[off as usize..];
                    if null(args[1]) {
                        rest.len() as u32
                    } else {
                        let n = rest.len().min(max as usize);
                        store(vm, args[1], &rest[..n]);
                        n as u32
                    }
                }
                _ => 0,
            }
        }
        "DdeFreeDataHandle" => u32::from(dde(vm)?.data.remove(&w(0)).is_some()),
        "DdeNameService" => {
            // (inst, hsz1, hsz2, afCmd): DNS_REGISTER 1, UNREGISTER 2, FILTERON 4, FILTEROFF 8
            let (inst, hsz, cmd) = (w(0), w(1), w(3));
            if !dde(vm)?.instances.contains_key(&inst) {
                0
            } else {
                let (registered, gone) = {
                    let i = dde(vm)?.instances.get_mut(&inst).unwrap();
                    if cmd & 4 != 0 {
                        i.filter_inits = true;
                    }
                    if cmd & 8 != 0 {
                        i.filter_inits = false;
                    }
                    let registered = cmd & 1 != 0 && hsz != 0 && !i.services.contains(&hsz);
                    if registered {
                        i.services.push(hsz);
                    }
                    let gone: Vec<u32> = if cmd & 2 == 0 {
                        Vec::new()
                    } else if hsz == 0 {
                        std::mem::take(&mut i.services)
                    } else {
                        i.services.retain(|&s| s != hsz);
                        vec![hsz]
                    };
                    (registered, gone)
                };
                if registered {
                    notify_services(vm, inst, &[hsz], XTYP_REGISTER)?;
                }
                if !gone.is_empty() {
                    notify_services(vm, inst, &gone, XTYP_UNREGISTER)?;
                }
                1
            }
        }
        "DdeConnect" => {
            let (inst, service, topic) = (w(0), w(1), w(2));
            if !dde(vm)?.instances.contains_key(&inst) {
                0
            } else {
                let c = connect(vm, inst, service, topic, false, 0)?;
                match c.first() {
                    Some(&h) => h,
                    None => {
                        set_error(vm, inst, DMLERR_NO_CONV_ESTABLISHED)?;
                        0
                    }
                }
            }
        }
        "DdeConnectList" => {
            // (inst, service, topic, hConvList, pCC)
            let (inst, service, topic, old) = (w(0), w(1), w(2), w(3));
            if !dde(vm)?.instances.contains_key(&inst) {
                0
            } else {
                let list = if old != 0 && dde(vm)?.lists.contains_key(&old) { old } else { dde(vm)?.handle(0x00f0_0000) };
                let convs = connect(vm, inst, service, topic, true, list)?;
                if convs.is_empty() && old == 0 {
                    set_error(vm, inst, DMLERR_NO_CONV_ESTABLISHED)?;
                    0
                } else {
                    dde(vm)?.lists.entry(list).or_default().extend(convs);
                    list
                }
            }
        }
        "DdeQueryNextServer" => {
            let (list, prev) = (w(0), w(1));
            let d = dde(vm)?;
            match d.lists.get(&list) {
                Some(l) => {
                    let i = if prev == 0 { Some(0) } else { l.iter().position(|&c| c == prev).map(|i| i + 1) };
                    i.and_then(|i| l.get(i)).copied().unwrap_or(0)
                }
                None => 0,
            }
        }
        "DdeDisconnect" => u32::from(disconnect(vm, w(0))?),
        "DdeDisconnectList" => match dde(vm)?.lists.remove(&w(0)) {
            Some(l) => {
                for c in l {
                    disconnect(vm, c)?;
                }
                1
            }
            None => 0,
        },
        "DdeReconnect" => {
            let conv = w(0);
            match dde(vm)?.convs.get(&conv).cloned() {
                Some(c) if c.client => conv,
                _ => 0,
            }
        }
        "DdeClientTransaction" => return transaction(vm, args, form),
        "DdeAbandonTransaction" => 1,
        "DdePostAdvise" => {
            let (inst, topic, item) = (w(0), w(1), w(2));
            if !dde(vm)?.instances.contains_key(&inst) {
                0
            } else {
                let servers: Vec<(u32, Conv)> = dde(vm)?.convs.iter().filter(|(_, c)| c.inst == inst && !c.client && (topic == 0 || c.topic == topic)).map(|(&h, c)| (h, c.clone())).collect();
                for (h, c) in servers {
                    let links: Vec<(u32, u32, u32)> = dde(vm)?.convs.get(&c.partner).map(|p| p.links.clone()).unwrap_or_default();
                    for (it, fmt, flags) in links.into_iter().filter(|l| item == 0 || l.0 == item) {
                        let data = callback(vm, inst, XTYP_ADVREQ, fmt, h, c.topic, it, 0, 1, 0)?;
                        // XTYPF_NODATA (2) sends a notification without data
                        let send = if flags & 2 != 0 { 0 } else { data };
                        let client = dde(vm)?.convs.get(&c.partner).map(|p| p.inst).unwrap_or(0);
                        callback(vm, client, XTYP_ADVDATA, fmt, c.partner, c.topic, it, send, 0, 0)?;
                    }
                }
                1
            }
        }
        "DdeQueryConvInfo" => {
            // (hConv, idTransaction, pConvInfo)
            let conv = w(0);
            match dde(vm)?.convs.get(&conv).cloned() {
                Some(c) => {
                    let cb = super::memory::read_fixed::<4>(vm, args[2]).map_or(0, u32::from_le_bytes) as usize;
                    let status = if c.client { 1 } else { 0 } | 4 | if c.links.is_empty() { 0 } else { 2 }; // ST_CLIENT, ST_CONNECTED, ST_ADVISE
                    let words = [cb as u32, c.user, c.partner, c.service, c.service, c.topic, 0, 0, 0, status, if c.connected { 2 } else { 0 }, 0, c.list];
                    let mut b: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
                    b.resize(96, 0);
                    b[52..56].copy_from_slice(&36u32.to_le_bytes());
                    b.truncate(cb.min(96));
                    store(vm, args[2], &b);
                    1
                }
                None => 0,
            }
        }
        "DdeSetUserHandle" => match dde(vm)?.convs.get_mut(&w(0)) {
            Some(c) => {
                c.user = w(2);
                1
            }
            None => 0,
        },
        "DdeEnableCallback" => {
            // EC_ENABLEALL 0, EC_ENABLEONE 0x80, EC_DISABLE 8, EC_QUERYWAITING 2
            let (inst, cmd) = (w(0), w(2));
            match dde(vm)?.instances.get_mut(&inst) {
                Some(_) if cmd == 2 => 0,
                Some(i) => {
                    i.enabled = cmd != 8;
                    1
                }
                None => 0,
            }
        }
        "DdeImpersonateClient" => u32::from(dde(vm)?.convs.contains_key(&w(0))),
        "DdeGetQualityOfService" | "DdeSetQualityOfService" => {
            // default SECURITY_QUALITY_OF_SERVICE: SecurityImpersonation, static tracking
            let qos: Vec<u8> = [12u32, 2, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
            let out = args[2];
            if name == "DdeGetQualityOfService" && !null(out) {
                store(vm, out, &qos);
            }
            1
        }
        _ => {
            state(vm)?.wininet.set_last_error(87);
            0
        }
    };
    let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed_form { i64::from(r as i32) } else { i64::from(r) }))
}

fn notify_services(vm: &mut Vm, from: u32, services: &[u32], kind: u32) -> Result<()> {
    let others: Vec<(u32, u32)> = dde(vm)?.instances.iter().filter(|(h, _)| **h != from).map(|(h, i)| (*h, i.flags)).collect();
    for s in services {
        let name = dde(vm)?.string(*s).map(str::to_owned).unwrap_or_default();
        // the instance-specific name is the service name with the instance
        let specific = dde(vm)?.intern(&format!("{name}(0x{from:08x})"));
        for &(o, flags) in &others {
            if !filtered(flags, kind) {
                callback(vm, o, kind, 0, 0, *s, specific, 0, 0, 0)?;
            }
        }
    }
    Ok(())
}

/// DdeClientTransaction(pData, cbData, hConv, hszItem, wFmt, wType,
/// dwTimeout, pdwResult).
fn transaction(vm: &mut Vm, args: &[Value], form: Value) -> Result<Value> {
    let w = |i: usize| args.get(i).and_then(|v| super::dword(*v)).unwrap_or(0);
    let (cb, conv, item, fmt, kind, timeout) = (w(1), w(2), w(3), w(4), w(5), w(6));
    let ret = |vm: &mut Vm, v: u32| -> Result<Value> {
        let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
        Ok(Value::Int(if signed_form { i64::from(v as i32) } else { i64::from(v) }))
    };
    let Some(c) = dde(vm)?.convs.get(&conv).cloned().filter(|c| c.client) else {
        return ret(vm, 0);
    };
    let Some(server) = dde(vm)?.convs.get(&c.partner).cloned() else {
        set_error(vm, c.inst, 0x400e)?; // DMLERR_SERVER_DIED
        return ret(vm, 0);
    };
    let server_flags = dde(vm)?.instances.get(&server.inst).map_or(0, |i| i.flags);
    let base = match kind & 0xfff0 {
        0x1030 => XTYP_ADVSTART,
        0x8040 => XTYP_ADVSTOP,
        0x4050 => XTYP_EXECUTE,
        0x4090 => XTYP_POKE,
        0x20b0 => XTYP_REQUEST,
        other => other,
    };
    // data from the caller: bytes, or a data handle when cbData is -1
    let data_handle = |vm: &mut Vm| -> Result<u32> {
        if cb == u32::MAX {
            Ok(w(0))
        } else {
            let bytes = if cb == 0 || null(args[0]) { Vec::new() } else { read_bytes(vm, args[0], cb as usize).map_err(|e| anyhow::anyhow!("DDE data ({e})"))? };
            new_data(vm, &bytes, item, fmt)
        }
    };
    if filtered(server_flags, base) {
        set_error(vm, c.inst, DMLERR_NOTPROCESSED)?;
        return ret(vm, 0);
    }
    let (result, status) = match base {
        XTYP_REQUEST => {
            let h = callback(vm, server.inst, XTYP_REQUEST, fmt, c.partner, c.topic, item, 0, 0, 0)?;
            (h, if h != 0 { DDE_FACK } else { 0 })
        }
        XTYP_POKE | XTYP_EXECUTE => {
            let h = data_handle(vm)?;
            let r = callback(vm, server.inst, base, fmt, c.partner, c.topic, item, h, 0, 0)?;
            (u32::from(r & DDE_FACK != 0), r)
        }
        XTYP_ADVSTART => {
            let ok = callback(vm, server.inst, XTYP_ADVSTART, fmt, c.partner, c.topic, item, 0, 0, 0)? != 0;
            if ok && let Some(x) = dde(vm)?.convs.get_mut(&conv) {
                x.links.retain(|l| !(l.0 == item && l.1 == fmt));
                x.links.push((item, fmt, kind & 0xf));
            }
            (u32::from(ok), if ok { DDE_FACK } else { 0 })
        }
        XTYP_ADVSTOP => {
            callback(vm, server.inst, XTYP_ADVSTOP, fmt, c.partner, c.topic, item, 0, 0, 0)?;
            if let Some(x) = dde(vm)?.convs.get_mut(&conv) {
                x.links.retain(|l| !(l.0 == item && l.1 == fmt));
            }
            (1, DDE_FACK)
        }
        _ => {
            set_error(vm, c.inst, DMLERR_INVALIDPARAMETER)?;
            return ret(vm, 0);
        }
    };
    if result == 0 {
        set_error(vm, c.inst, DMLERR_NOTPROCESSED)?;
    }
    if !null(args[7]) {
        put32(vm, args[7], status).ok();
    }
    if timeout == u32::MAX {
        // TIMEOUT_ASYNC: the transaction id is returned and completion reported
        let d = dde(vm)?;
        let id = d.handle(0x0010_0000);
        if !null(args[7]) {
            put32(vm, args[7], id).ok();
        }
        callback(vm, c.inst, XTYP_XACT_COMPLETE, fmt, conv, c.topic, item, if base == XTYP_REQUEST { result } else { 0 }, id, status)?;
        return ret(vm, 1);
    }
    ret(vm, result)
}
