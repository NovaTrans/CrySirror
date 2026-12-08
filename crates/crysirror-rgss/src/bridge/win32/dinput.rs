// SPDX-License-Identifier: MPL-2.0
//! DirectInput 3 to 8 for guest code (dinput.dll and dinput8.dll): the
//! system keyboard and mouse and the host's game controllers as devices,
//! application data formats (DIDATAFORMAT) matched to device objects,
//! immediate and buffered data, properties (ranges, dead zones, saturation,
//! axis mode, buffer size), object and device enumeration in ANSI and
//! Unicode, and DirectInput 8 action mapping. State is sampled from the
//! shared input services whenever the guest reads it, so changes between
//! two reads are coalesced into one buffered event per object.
//!
//! The host has no force-feedback output and no mouse-wheel delta; devices
//! report no DIDC_FORCEFEEDBACK and effect creation fails with
//! DIERR_UNSUPPORTED, as on a device without actuators. The control panel
//! and the device configuration UI are not available (DIERR_UNSUPPORTED).
use super::{
    directx::{Kind, arg, dx, finish, object, r, release, w},
    guest::{self, Return},
    state,
};
use anyhow::Result;
use crysirror_ruby::Vm;
use crysirror_win32::user32::keyboard;
use std::collections::VecDeque;

const DI_OK: u32 = 0;
const DI_NOTATTACHED: u32 = 1;
const DI_BUFFEROVERFLOW: u32 = 1;
const DI_NOEFFECT: u32 = 1;
const E_POINTER: u32 = 0x8000_4003;
const E_NOINTERFACE: u32 = 0x8000_4002;
const DIERR_INVALIDPARAM: u32 = 0x8007_0057;
const DIERR_NOTACQUIRED: u32 = 0x8007_000c;
const DIERR_INPUTLOST: u32 = 0x8007_001e;
const DIERR_NOTINITIALIZED: u32 = 0x8007_0015;
const DIERR_DEVICENOTREG: u32 = 0x8004_0154;
const DIERR_UNSUPPORTED: u32 = 0x8000_4001;
const DIERR_ACQUIRED: u32 = 0x8007_00aa;
const DIERR_OBJECTNOTFOUND: u32 = 0x8007_0002;
const DIERR_NOTFOUND: u32 = 0x8007_0002;
const DIERR_OLDDIRECTINPUTVERSION: u32 = 0x8007_047e;
const DIERR_BETADIRECTINPUTVERSION: u32 = 0x8007_0481;
const DIERR_NOAGGREGATION: u32 = 0x8004_0110;
const DIERR_OTHERAPPHASPRIO: u32 = 0x8007_0005;
const DIERR_NOTBUFFERED: u32 = 0x8004_0207;

type Guid = [u8; 16];

const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> Guid {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]]
}
const BFC7: [u8; 8] = [0xbf, 0xc7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00];
const GUID_X: Guid = guid(0xa36d02e0, 0xc9f3, 0x11cf, BFC7);
const GUID_Y: Guid = guid(0xa36d02e1, 0xc9f3, 0x11cf, BFC7);
const GUID_Z: Guid = guid(0xa36d02e2, 0xc9f3, 0x11cf, BFC7);
const GUID_RX: Guid = guid(0xa36d02f4, 0xc9f3, 0x11cf, BFC7);
const GUID_RY: Guid = guid(0xa36d02f5, 0xc9f3, 0x11cf, BFC7);
const GUID_RZ: Guid = guid(0xa36d02e3, 0xc9f3, 0x11cf, BFC7);
const GUID_BUTTON: Guid = guid(0xa36d02f0, 0xc9f3, 0x11cf, BFC7);
const GUID_KEY: Guid = guid(0x55728220, 0xd33c, 0x11cf, BFC7);
const GUID_POV: Guid = guid(0xa36d02f2, 0xc9f3, 0x11cf, BFC7);
const GUID_SYSMOUSE: Guid = guid(0x6f1d2b60, 0xd5a0, 0x11cf, BFC7);
const GUID_SYSKEYBOARD: Guid = guid(0x6f1d2b61, 0xd5a0, 0x11cf, BFC7);
const GUID_SYSMOUSE_EM: Guid = guid(0x6f1d2b80, 0xd5a0, 0x11cf, BFC7);
const GUID_SYSMOUSE_EM2: Guid = guid(0x6f1d2b81, 0xd5a0, 0x11cf, BFC7);
const GUID_SYSKEYBOARD_EM: Guid = guid(0x6f1d2b82, 0xd5a0, 0x11cf, BFC7);
const GUID_SYSKEYBOARD_EM2: Guid = guid(0x6f1d2b83, 0xd5a0, 0x11cf, BFC7);
/// Instance GUIDs of the host controllers (index in the low byte of data1).
const JOYSTICK_INSTANCE: u32 = 0x9e57_3e00;
const JOYSTICK_TAIL: [u8; 8] = [0x43, 0x72, 0x79, 0x53, 0x69, 0x72, 0x72, 0x00];
/// The controllers' product GUID in the DirectInput "PIDVID" form.
const JOYSTICK_PRODUCT: Guid = guid(0x0001_0000, 0, 0, [0, 0, 0x50, 0x49, 0x44, 0x56, 0x49, 0x44]);

const IID_UNKNOWN: Guid = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_CLASS_FACTORY: Guid = [1, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
pub(super) const CLSID_DIRECTINPUT: Guid = guid(0x25e609e0, 0xb259, 0x11cf, BFC7);
pub(super) const CLSID_DIRECTINPUT8: Guid = guid(0x25e609e4, 0xb259, 0x11cf, BFC7);

const IIDS: &[(&str, Guid)] = &[
    ("IUnknown", [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]),
    ("IDirectInput", guid(0x89521360, 0xaa8a, 0x11cf, BFC7)),
    ("IDirectInputW", guid(0x89521361, 0xaa8a, 0x11cf, BFC7)),
    ("IDirectInput2A", guid(0x5944e662, 0xaa8a, 0x11cf, BFC7)),
    ("IDirectInput2W", guid(0x5944e663, 0xaa8a, 0x11cf, BFC7)),
    ("IDirectInput7A", guid(0x9a4cb684, 0x236d, 0x11d3, [0x8e, 0x9d, 0x00, 0xc0, 0x4f, 0x68, 0x44, 0xae])),
    ("IDirectInput7W", guid(0x9a4cb685, 0x236d, 0x11d3, [0x8e, 0x9d, 0x00, 0xc0, 0x4f, 0x68, 0x44, 0xae])),
    ("IDirectInput8A", guid(0xbf798030, 0x483a, 0x4da2, [0xaa, 0x99, 0x5d, 0x64, 0xed, 0x36, 0x97, 0x00])),
    ("IDirectInput8W", guid(0xbf798031, 0x483a, 0x4da2, [0xaa, 0x99, 0x5d, 0x64, 0xed, 0x36, 0x97, 0x00])),
    ("IDirectInputDevice", guid(0x5944e680, 0xc92e, 0x11cf, BFC7)),
    ("IDirectInputDeviceW", guid(0x5944e681, 0xc92e, 0x11cf, BFC7)),
    ("IDirectInputDevice2A", guid(0x5944e682, 0xc92e, 0x11cf, BFC7)),
    ("IDirectInputDevice2W", guid(0x5944e683, 0xc92e, 0x11cf, BFC7)),
    ("IDirectInputDevice7A", guid(0x57d7c6bc, 0x2356, 0x11d3, [0x8e, 0x9d, 0x00, 0xc0, 0x4f, 0x68, 0x44, 0xae])),
    ("IDirectInputDevice7W", guid(0x57d7c6bd, 0x2356, 0x11d3, [0x8e, 0x9d, 0x00, 0xc0, 0x4f, 0x68, 0x44, 0xae])),
    ("IDirectInputDevice8A", guid(0x54d41080, 0xdc15, 0x4833, [0xa4, 0x1b, 0x74, 0x8f, 0x73, 0xa3, 0x81, 0x79])),
    ("IDirectInputDevice8W", guid(0x54d41081, 0xdc15, 0x4833, [0xa4, 0x1b, 0x74, 0x8f, 0x73, 0xa3, 0x81, 0x79])),
];

/// A COM interface name by its IID.
pub(super) fn interface_of(iid: &Guid) -> Option<&'static str> {
    IIDS.iter().find(|(_, g)| g == iid).map(|(n, _)| *n)
}

fn wide(interface: &str) -> bool {
    interface.ends_with('W')
}
/// The DirectInput interface level of an interface name (3, 5, 7 or 8).
fn level(interface: &str) -> u32 {
    if interface.contains('8') {
        8
    } else if interface.contains('7') {
        7
    } else if interface.contains('2') {
        5
    } else {
        3
    }
}
fn device_interface(level: u32, wide: bool) -> &'static str {
    match (level, wide) {
        (8, false) => "IDirectInputDevice8A",
        (8, true) => "IDirectInputDevice8W",
        (7, false) => "IDirectInputDevice7A",
        (7, true) => "IDirectInputDevice7W",
        (5, false) => "IDirectInputDevice2A",
        (5, true) => "IDirectInputDevice2W",
        (_, false) => "IDirectInputDevice",
        (_, true) => "IDirectInputDeviceW",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DevKind {
    Keyboard,
    Mouse,
    Joystick(usize),
}

/// One device object: type id (DIDFT_*), native offset, GUID, name.
#[derive(Clone, Debug)]
struct Obj {
    ty: u32,
    ofs: u32,
    guid: Guid,
    name: String,
    /// Source in the raw sample: key index, axis index, button index, POV.
    source: Source,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Key(usize),
    Axis(usize),
    Button(usize),
    Pov,
}

const DIDFT_RELAXIS: u32 = 1;
const DIDFT_ABSAXIS: u32 = 2;
const DIDFT_AXIS: u32 = 3;
const DIDFT_PSHBUTTON: u32 = 4;
const DIDFT_BUTTON: u32 = 0xc;
const DIDFT_POV: u32 = 0x10;
const DIDFT_ANYINSTANCE: u32 = 0x00ff_ff00;
const DIDFT_OPTIONAL: u32 = 0x8000_0000;

fn objects(kind: DevKind) -> Vec<Obj> {
    let instance = |n: u32| n << 8;
    match kind {
        DevKind::Keyboard => {
            let mut v: Vec<Obj> = Vec::new();
            for &(_, scan, ext, name) in keyboard::keys() {
                let dik = u32::from(scan & 0x7f) | if ext { 0x80 } else { 0 };
                if dik == 0 || v.iter().any(|o| o.ofs == dik) {
                    continue;
                }
                v.push(Obj { ty: DIDFT_PSHBUTTON | instance(dik), ofs: dik, guid: GUID_KEY, name: name.into(), source: Source::Key(dik as usize) });
            }
            v.sort_by_key(|o| o.ofs);
            v
        }
        DevKind::Mouse => {
            let mut v = vec![
                Obj { ty: DIDFT_RELAXIS | instance(0), ofs: 0, guid: GUID_X, name: "X Axis".into(), source: Source::Axis(0) },
                Obj { ty: DIDFT_RELAXIS | instance(1), ofs: 4, guid: GUID_Y, name: "Y Axis".into(), source: Source::Axis(1) },
                Obj { ty: DIDFT_RELAXIS | instance(2), ofs: 8, guid: GUID_Z, name: "Wheel".into(), source: Source::Axis(2) },
            ];
            for i in 0..5u32 {
                v.push(Obj { ty: DIDFT_PSHBUTTON | instance(i), ofs: 12 + i, guid: GUID_BUTTON, name: format!("Button {i}"), source: Source::Button(i as usize) });
            }
            v
        }
        DevKind::Joystick(_) => {
            // DIJOYSTATE layout: lX, lY, lZ, lRx, lRy, lRz, sliders, POVs, buttons
            let axes = [(GUID_X, "X Axis", 0u32), (GUID_Y, "Y Axis", 4), (GUID_Z, "Z Axis", 8), (GUID_RX, "X Rotation", 12), (GUID_RY, "Y Rotation", 16), (GUID_RZ, "Z Rotation", 20)];
            let mut v: Vec<Obj> = axes.iter().enumerate().map(|(i, (g, n, o))| Obj { ty: DIDFT_ABSAXIS | instance(i as u32), ofs: *o, guid: *g, name: (*n).into(), source: Source::Axis(i) }).collect();
            v.push(Obj { ty: DIDFT_POV | instance(0), ofs: 32, guid: GUID_POV, name: "Hat Switch".into(), source: Source::Pov });
            for i in 0..13u32 {
                v.push(Obj { ty: DIDFT_PSHBUTTON | instance(i), ofs: 48 + i, guid: GUID_BUTTON, name: format!("Button {i}"), source: Source::Button(i as usize) });
            }
            v
        }
    }
}

/// An application data format entry matched to a device object.
#[derive(Clone, Debug)]
struct Mapped {
    /// Index into the device's objects, or None for an unmatched entry.
    object: Option<usize>,
    ofs: u32,
    ty: u32,
    app_data: u32,
}

#[derive(Clone, Debug)]
pub(super) struct Device {
    kind: DevKind,
    level: u32,
    wide: bool,
    objs: Vec<Obj>,
    format: Option<(u32, Vec<Mapped>)>,
    acquired: bool,
    coop: u32,
    event: u32,
    buffer: u32,
    queue: VecDeque<[u32; 5]>,
    overflow: bool,
    sequence: u32,
    /// The last sample (raw values per object index).
    last: Vec<i32>,
    /// Absolute pointer position for DIPROPAXISMODE_ABS.
    absolute: bool,
    position: [i32; 3],
    /// Per-object ranges, dead zones and saturations.
    range: Vec<(i32, i32)>,
    deadzone: Vec<u32>,
    saturation: Vec<u32>,
    calibrated: bool,
    autocenter: u32,
    gain: u32,
    user: String,
    action: bool,
}

impl Device {
    fn new(kind: DevKind, level: u32, wide: bool) -> Self {
        let objs = objects(kind);
        let n = objs.len();
        Self {
            kind,
            level,
            wide,
            last: vec![0; n],
            range: vec![(0, 65535); n],
            deadzone: vec![0; n],
            saturation: vec![10000; n],
            objs,
            format: None,
            acquired: false,
            coop: 0,
            event: 0,
            buffer: 0,
            queue: VecDeque::new(),
            overflow: false,
            sequence: 0,
            absolute: false,
            position: [0; 3],
            calibrated: true,
            autocenter: 1,
            gain: 10000,
            user: String::new(),
            action: false,
        }
    }
    fn counts(&self) -> (u32, u32, u32) {
        let axes = self.objs.iter().filter(|o| o.ty & DIDFT_AXIS != 0).count() as u32;
        let buttons = self.objs.iter().filter(|o| o.ty & DIDFT_BUTTON != 0).count() as u32;
        let povs = self.objs.iter().filter(|o| o.ty & DIDFT_POV != 0).count() as u32;
        (axes, buttons, povs)
    }
    fn dev_type(&self) -> u32 {
        match (self.kind, self.level >= 8) {
            // DI8DEVTYPE_KEYBOARD|PCENH, DI8DEVTYPE_MOUSE|TRADITIONAL, DI8DEVTYPE_GAMEPAD|STANDARD + HID
            (DevKind::Keyboard, true) => 0x0413,
            (DevKind::Mouse, true) => 0x0212,
            (DevKind::Joystick(_), true) => 0x0001_0215,
            // DIDEVTYPE_KEYBOARD|PCENH, DIDEVTYPE_MOUSE|TRADITIONAL, DIDEVTYPE_JOYSTICK|GAMEPAD + HID
            (DevKind::Keyboard, false) => 0x0403,
            (DevKind::Mouse, false) => 0x0202,
            (DevKind::Joystick(_), false) => 0x0001_0804,
        }
    }
}

fn instance_guid(kind: DevKind) -> Guid {
    match kind {
        DevKind::Keyboard => GUID_SYSKEYBOARD,
        DevKind::Mouse => GUID_SYSMOUSE,
        DevKind::Joystick(i) => guid(JOYSTICK_INSTANCE | i as u32, 0x5c3a, 0x11d3, JOYSTICK_TAIL),
    }
}
fn product_guid(kind: DevKind) -> Guid {
    match kind {
        DevKind::Joystick(_) => JOYSTICK_PRODUCT,
        k => instance_guid(k),
    }
}
fn names(kind: DevKind) -> (&'static str, &'static str) {
    match kind {
        DevKind::Keyboard => ("キーボード", "キーボード"),
        DevKind::Mouse => ("マウス", "マウス"),
        DevKind::Joystick(_) => ("ゲーム コントローラー", "ゲーム コントローラー"),
    }
}

/// The host's attached devices.
fn devices(vm: &mut Vm) -> Result<Vec<DevKind>> {
    let mut v = vec![DevKind::Keyboard, DevKind::Mouse];
    for i in 0..4 {
        if super::window::controller(vm, i)?.is_some() {
            v.push(DevKind::Joystick(i));
        }
    }
    Ok(v)
}

fn kind_of_guid(vm: &mut Vm, g: &Guid) -> Result<Option<DevKind>> {
    Ok(match *g {
        GUID_SYSKEYBOARD | GUID_SYSKEYBOARD_EM | GUID_SYSKEYBOARD_EM2 => Some(DevKind::Keyboard),
        GUID_SYSMOUSE | GUID_SYSMOUSE_EM | GUID_SYSMOUSE_EM2 => Some(DevKind::Mouse),
        _ => devices(vm)?.into_iter().find(|k| matches!(k, DevKind::Joystick(_)) && (instance_guid(*k) == *g || product_guid(*k) == *g)),
    })
}

fn read_guid(vm: &mut Vm, p: u32) -> Result<Guid> {
    let mut g = [0u8; 16];
    state(vm)?.win32_memory.read(p, &mut g).map_err(|e| anyhow::anyhow!("GUID ({e})"))?;
    Ok(g)
}
fn write(vm: &mut Vm, p: u32, b: &[u8]) -> Result<()> {
    state(vm)?.win32_memory.write(p, b).map_err(|e| anyhow::anyhow!("DirectInput structure ({e})"))
}
fn put_str(b: &mut [u8], at: usize, s: &str, wide: bool, chars: usize) {
    let e = super::kernel::encode(s, wide);
    let unit = if wide { 2 } else { 1 };
    let n = e.len().min((chars - 1) * unit);
    b[at..at + n].copy_from_slice(&e[..n]);
}

/// DIDEVICEINSTANCE (A 580/560 bytes, W 1100/1080 bytes for DirectX 3).
fn device_instance(kind: DevKind, level: u32, wide: bool, size: u32) -> Vec<u8> {
    let (full, old) = if wide { (1100, 1080) } else { (580, 560) };
    let size = if size == old { old } else { full };
    let mut b = vec![0u8; size as usize];
    b[..4].copy_from_slice(&size.to_le_bytes());
    b[4..20].copy_from_slice(&instance_guid(kind));
    b[20..36].copy_from_slice(&product_guid(kind));
    let dev = Device::new(kind, level, wide);
    b[36..40].copy_from_slice(&dev.dev_type().to_le_bytes());
    let (inst, prod) = names(kind);
    let chars = 260;
    let unit = if wide { 2 } else { 1 };
    put_str(&mut b, 40, inst, wide, chars);
    put_str(&mut b, 40 + chars * unit, prod, wide, chars);
    if size == full {
        // guidFFDriver stays zero; HID usage page and usage
        let at = 40 + 2 * chars * unit + 16;
        let (page, usage): (u16, u16) = match kind {
            DevKind::Keyboard => (1, 6),
            DevKind::Mouse => (1, 2),
            DevKind::Joystick(_) => (1, 5),
        };
        b[at..at + 2].copy_from_slice(&page.to_le_bytes());
        b[at + 2..at + 4].copy_from_slice(&usage.to_le_bytes());
    }
    b
}

/// DIDEVICEOBJECTINSTANCE (A 316/292, W 576/552).
fn object_instance(o: &Obj, ofs: u32, wide: bool, size: u32) -> Vec<u8> {
    let (full, old) = if wide { (576, 552) } else { (316, 292) };
    let size = if size == old { old } else { full };
    let mut b = vec![0u8; size as usize];
    b[..4].copy_from_slice(&size.to_le_bytes());
    b[4..20].copy_from_slice(&o.guid);
    b[20..24].copy_from_slice(&ofs.to_le_bytes());
    b[24..28].copy_from_slice(&o.ty.to_le_bytes());
    // DIDOI_ASPECTPOSITION for axes
    let flags = if o.ty & DIDFT_AXIS != 0 { 0x100u32 } else { 0 };
    b[28..32].copy_from_slice(&flags.to_le_bytes());
    put_str(&mut b, 32, &o.name, wide, 260);
    b
}

fn dev(vm: &mut Vm, this: u32) -> Result<Option<(u32, Device)>> {
    let d = dx(vm)?;
    let Some(&id) = d.objects.get(&this) else { return Ok(None) };
    Ok(match &d.states[&id].0 {
        Kind::InputDevice(x) => Some((id, (**x).clone())),
        _ => None,
    })
}
fn put_dev(vm: &mut Vm, id: u32, device: Device) -> Result<()> {
    if let Some((Kind::InputDevice(x), _)) = dx(vm)?.states.get_mut(&id) {
        **x = device;
    }
    Ok(())
}

/// Raw values of every object: keys 0x80/0, axes in [-32768, 32767] (or
/// relative counts for the mouse), buttons 0x80/0, POV hundredths or -1.
fn sample(vm: &mut Vm, d: &Device) -> Result<Vec<i32>> {
    Ok(match d.kind {
        DevKind::Keyboard => {
            let down = super::window::key_states(vm)?;
            let mut dik = [0i32; 256];
            for vk in 8..255u32 {
                if down[vk as usize] {
                    let scan = keyboard::map_virtual_key(vk, 4);
                    let k = (scan & 0x7f) | if scan & 0xe000 != 0 { 0x80 } else { 0 };
                    if k != 0 {
                        dik[k as usize] = 0x80;
                    }
                }
            }
            d.objs.iter().map(|o| if let Source::Key(k) = o.source { dik[k] } else { 0 }).collect()
        }
        DevKind::Mouse => {
            let (dx_, dy_) = super::window::pointer_delta(vm)?;
            let down = super::window::key_states(vm)?;
            let swapped = state(vm)?.win32_ui.user.session.swapped_buttons;
            let buttons = [if swapped { 2 } else { 1 }, if swapped { 1 } else { 2 }, 4, 5, 6];
            d.objs.iter().map(|o| match o.source {
                Source::Axis(0) => dx_,
                Source::Axis(1) => dy_,
                Source::Button(i) => if down[buttons[i]] { 0x80 } else { 0 },
                _ => 0,
            }).collect()
        }
        DevKind::Joystick(i) => {
            let Some((axes, buttons)) = super::window::controller(vm, i)? else { return Ok(Vec::new()) };
            let info = crysirror_win32::winmm::joy_info(&axes, &buttons);
            let raw = [axes[0], axes[1], axes[4], axes[2], axes[3], axes[5]];
            d.objs.iter().map(|o| match o.source {
                Source::Axis(a) => (raw[a].clamp(-1., 1.) * 32767.) as i32,
                Source::Button(b) => if info[8] >> b & 1 != 0 { 0x80 } else { 0 },
                Source::Pov => if info[10] == 0xffff { -1 } else { info[10] as i32 },
                Source::Key(_) => 0,
            }).collect()
        }
    })
}

/// A raw axis sample in the object's range after dead zone and saturation.
fn scale(d: &Device, i: usize, raw: i32) -> i32 {
    let f = f64::from(raw) / 32767.;
    let dz = f64::from(d.deadzone[i]) / 10000.;
    let sat = (f64::from(d.saturation[i]) / 10000.).max(dz + 1e-6);
    let mag = f.abs();
    let m = if mag <= dz { 0. } else if mag >= sat { 1. } else { (mag - dz) / (sat - dz) };
    let f = m.copysign(f);
    let (lo, hi) = d.range[i];
    (f64::from(lo) + (f + 1.) / 2. * (f64::from(hi) - f64::from(lo))).round() as i32
}

/// Fold a new sample into the device: buffered events for changed objects
/// and the absolute mouse position. Returns the value of each object as
/// the application sees it.
fn update(vm: &mut Vm, d: &mut Device) -> Result<Vec<i32>> {
    let raw = sample(vm, d)?;
    if raw.len() != d.objs.len() {
        return Ok(vec![0; d.objs.len()]);
    }
    let time = (state(vm)?.win32_clock.counter() / 10_000) as u32;
    let mut values = Vec::with_capacity(raw.len());
    let mut changed = false;
    for (i, o) in d.objs.iter().enumerate() {
        let v = match (d.kind, o.source) {
            (DevKind::Mouse, Source::Axis(a)) if a < 3 => {
                d.position[a] += raw[i];
                if d.absolute { d.position[a] } else { raw[i] }
            }
            (DevKind::Joystick(_), Source::Axis(_)) => scale(d, i, raw[i]),
            _ => raw[i],
        };
        let differs = match (d.kind, o.source) {
            (DevKind::Mouse, Source::Axis(_)) => raw[i] != 0,
            _ => v != d.last[i],
        };
        if differs {
            changed = true;
            if d.buffer > 0
                && let Some((_, map)) = &d.format
                && let Some(m) = map.iter().find(|m| m.object == Some(i))
            {
                if d.queue.len() as u32 >= d.buffer {
                    d.queue.pop_front();
                    d.overflow = true;
                }
                d.sequence = d.sequence.wrapping_add(1);
                d.queue.push_back([m.ofs, v as u32, time, d.sequence, m.app_data]);
            }
        }
        if !matches!((d.kind, o.source), (DevKind::Mouse, Source::Axis(_))) {
            d.last[i] = v;
        }
        values.push(v);
    }
    if changed && d.event != 0 {
        let _ = state(vm)?.win32_events.set(d.event);
    }
    Ok(values)
}

/// Match DIDATAFORMAT entries to device objects.
fn parse_format(vm: &mut Vm, d: &Device, p: u32) -> Result<Result<(u32, Vec<Mapped>), u32>> {
    let size = r(vm, p)?;
    let (obj_size, flags, data_size, count, list) = (r(vm, p + 4)?, r(vm, p + 8)?, r(vm, p + 12)?, r(vm, p + 16)?, r(vm, p + 20)?);
    if size != 24 || obj_size != 16 || count > 4096 || data_size % 4 != 0 || data_size > 0x10000 {
        return Ok(Err(DIERR_INVALIDPARAM));
    }
    let _ = flags;
    let mut used = vec![false; d.objs.len()];
    let mut map = Vec::new();
    for i in 0..count {
        let e = list + i * 16;
        let (pguid, ofs, ty, _f) = (r(vm, e)?, r(vm, e + 4)?, r(vm, e + 8)?, r(vm, e + 12)?);
        let g = if pguid != 0 { Some(read_guid(vm, pguid)?) } else { None };
        let any = ty & DIDFT_ANYINSTANCE == DIDFT_ANYINSTANCE;
        let inst = (ty >> 8) & 0xffff;
        let found = d.objs.iter().enumerate().position(|(k, o)| {
            !used[k]
                && g.is_none_or(|g| g == o.guid)
                && (ty & 0xff == 0 || ty & o.ty & 0x1f != 0)
                && (any || (o.ty >> 8) & 0xffff == inst)
        });
        if found.is_none() && ty & DIDFT_OPTIONAL == 0 {
            return Ok(Err(DIERR_INVALIDPARAM));
        }
        let width = if ty & DIDFT_BUTTON != 0 { 1 } else { 4 };
        if ofs + width > data_size {
            return Ok(Err(DIERR_INVALIDPARAM));
        }
        if let Some(k) = found {
            used[k] = true;
        }
        map.push(Mapped { object: found, ofs, ty, app_data: 0 });
    }
    Ok(Ok((data_size, map)))
}

/// The state buffer for the current format.
fn state_bytes(d: &Device, values: &[i32]) -> Vec<u8> {
    let Some((size, map)) = &d.format else { return Vec::new() };
    let mut b = vec![0u8; *size as usize];
    for m in map {
        let at = m.ofs as usize;
        match m.object {
            Some(i) => {
                let o = &d.objs[i];
                if o.ty & DIDFT_BUTTON != 0 {
                    if d.action {
                        b[at..at + 4].copy_from_slice(&(values[i] as u32).to_le_bytes());
                    } else {
                        b[at] = values[i] as u8;
                    }
                } else {
                    b[at..at + 4].copy_from_slice(&values[i].to_le_bytes());
                }
            }
            // an unmatched POV reads as centered
            None if m.ty & DIDFT_POV != 0 => b[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes()),
            None => {}
        }
    }
    b
}

/// The object a property or GetObjectInfo call names (DIPH_DEVICE 0,
/// BYOFFSET 1, BYID 2, BYUSAGE 3); None for the whole device.
fn find_object(d: &Device, obj: u32, how: u32) -> Result<Option<usize>, u32> {
    match how {
        0 if obj == 0 => Ok(None),
        0 => Err(DIERR_INVALIDPARAM),
        1 => {
            let i = match &d.format {
                Some((_, map)) => map.iter().find(|m| m.ofs == obj).and_then(|m| m.object),
                None => return Err(DIERR_NOTINITIALIZED),
            };
            i.map(Some).ok_or(DIERR_OBJECTNOTFOUND)
        }
        2 => d.objs.iter().position(|o| o.ty & 0x00ff_ffff == obj & 0x00ff_ffff).map(Some).ok_or(DIERR_OBJECTNOTFOUND),
        3 => Err(DIERR_UNSUPPORTED),
        _ => Err(DIERR_INVALIDPARAM),
    }
}

/// Handle an IDirectInput* or IDirectInputDevice* method.
pub(super) fn call(vm: &mut Vm, interface: &'static str, method: &str) -> Result<Option<Return>> {
    let this = arg(vm, 0)?;
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let argc = argument_count(interface, method);
    let wide = wide(interface);
    let level = level(interface);
    let is_device = interface.starts_with("IDirectInputDevice");
    if interface == "IClassFactory" {
        let result = match method {
            "QueryInterface" => {
                let (iid, out) = (a(vm, 0)?, a(vm, 1)?);
                let id = read_guid(vm, iid)?;
                if id == IID_UNKNOWN || id == IID_CLASS_FACTORY {
                    let n = r(vm, this + 4)? + 1;
                    w(vm, this + 4, n)?;
                    w(vm, out, this)?;
                    DI_OK
                } else {
                    w(vm, out, 0)?;
                    E_NOINTERFACE
                }
            }
            "AddRef" => {
                let n = r(vm, this + 4)? + 1;
                w(vm, this + 4, n)?;
                n
            }
            "Release" => release(vm, this)?,
            "CreateInstance" => {
                // an uninitialized DirectInput object; the caller runs Initialize
                let (outer, iid, out) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
                let id = read_guid(vm, iid)?;
                let target = match interface_of(&id) {
                    Some("IUnknown") => Some("IDirectInput8A"),
                    Some(t) if t.starts_with("IDirectInput8") => Some(t),
                    _ => None,
                };
                match target {
                    _ if out == 0 => E_POINTER,
                    _ if outer != 0 => DIERR_NOAGGREGATION,
                    Some(t) => {
                        let o = object(vm, t, Some(Kind::Input), None)?;
                        w(vm, out, o)?;
                        DI_OK
                    }
                    None => {
                        w(vm, out, 0)?;
                        E_NOINTERFACE
                    }
                }
            }
            "LockServer" => DI_OK,
            _ => DIERR_UNSUPPORTED,
        };
        let argc = match method { "AddRef" | "Release" => 0, "LockServer" => 1, "QueryInterface" => 2, _ => 3 };
        return finish(vm, result, argc);
    }
    let result: u32 = match method {
        "QueryInterface" => {
            let (iid, out) = (a(vm, 0)?, a(vm, 1)?);
            let id = read_guid(vm, iid)?;
            let target = match interface_of(&id) {
                Some("IUnknown") => Some(interface),
                Some(t) if t.starts_with("IDirectInputDevice") == is_device => Some(t),
                _ => None,
            };
            match target {
                Some(t) => {
                    let share = dx(vm)?.objects.get(&this).copied();
                    let o = object(vm, t, None, share)?;
                    w(vm, out, o)?;
                    DI_OK
                }
                None => {
                    w(vm, out, 0)?;
                    E_NOINTERFACE
                }
            }
        }
        "AddRef" => {
            let n = r(vm, this + 4)? + 1;
            w(vm, this + 4, n)?;
            n
        }
        "Release" => release(vm, this)?,
        // ---- IDirectInput*
        "CreateDevice" | "CreateDeviceEx" => {
            let ex = method == "CreateDeviceEx";
            let (g, out, outer) = if ex { (a(vm, 0)?, a(vm, 2)?, a(vm, 3)?) } else { (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?) };
            let iface = if ex {
                let p = a(vm, 1)?;
                let iid = read_guid(vm, p)?;
                match interface_of(&iid) {
                    Some(t) if t.starts_with("IDirectInputDevice") => Some(t),
                    _ => None,
                }
            } else {
                Some(device_interface(level, wide))
            };
            if out == 0 {
                E_POINTER
            } else if outer != 0 {
                w(vm, out, 0)?;
                DIERR_NOAGGREGATION
            } else if let Some(iface) = iface {
                let g = read_guid(vm, g)?;
                match kind_of_guid(vm, &g)? {
                    Some(kind) => {
                        let o = object(vm, iface, Some(Kind::InputDevice(Box::new(Device::new(kind, level, wide)))), None)?;
                        w(vm, out, o)?;
                        DI_OK
                    }
                    None => {
                        w(vm, out, 0)?;
                        DIERR_DEVICENOTREG
                    }
                }
            } else {
                w(vm, out, 0)?;
                E_NOINTERFACE
            }
        }
        "EnumDevices" => {
            let (ty, callback, context, flags) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?);
            let list = devices(vm)?;
            // DIEDFL_FORCEFEEDBACK 0x100: no device has actuators
            let wanted: Vec<DevKind> = list.into_iter().filter(|k| {
                let t = Device::new(*k, level, wide).dev_type() & 0xff;
                let class_ok = match (level >= 8, ty) {
                    (_, 0) => true,
                    (true, 1) => false,
                    (true, 2) => matches!(k, DevKind::Mouse),
                    (true, 3) => matches!(k, DevKind::Keyboard),
                    (true, 4) => matches!(k, DevKind::Joystick(_)),
                    (_, n) => t == n,
                };
                class_ok && flags & 0x100 == 0
            }).collect();
            let size = if wide { 1100 } else { 580 };
            let inst = guest::esp(vm)?.wrapping_sub(0x1000) & !15;
            for k in wanted {
                let b = device_instance(k, level, wide, size);
                write(vm, inst, &b)?;
                match guest::call_regs(vm, callback, &[inst, context], &[])? {
                    Return::Value(0) => break,
                    Return::Value(_) => {}
                    unwound => return Ok(Some(unwound)),
                }
            }
            DI_OK
        }
        "GetDeviceStatus" => {
            let p = a(vm, 0)?;
            let g = read_guid(vm, p)?;
            match kind_of_guid(vm, &g)? {
                Some(_) => DI_OK,
                None if g[..4] == JOYSTICK_INSTANCE.to_le_bytes() || g[..4] == [0x70, 0x2b, 0x1d, 0x6f] => DI_NOTATTACHED,
                None => DIERR_DEVICENOTREG,
            }
        }
        "RunControlPanel" if !is_device => DIERR_UNSUPPORTED,
        "Initialize" if !is_device => {
            let version = a(vm, 1)?;
            version_check(level, version)
        }
        "FindDevice" => DIERR_DEVICENOTREG,
        "EnumDevicesBySemantics" => return enum_by_semantics(vm, interface, argc),
        "ConfigureDevices" => DIERR_UNSUPPORTED,
        // ---- IDirectInputDevice*
        _ if is_device => return device_call(vm, interface, method, this, argc),
        _ => DIERR_UNSUPPORTED,
    };
    finish(vm, result, argc)
}

fn version_check(level: u32, version: u32) -> u32 {
    if level >= 8 {
        if version < 0x0800 { DIERR_OLDDIRECTINPUTVERSION } else if version > 0x0800 { DIERR_BETADIRECTINPUTVERSION } else { DI_OK }
    } else if version == 0 {
        DIERR_NOTINITIALIZED
    } else if version < 0x0300 {
        DIERR_OLDDIRECTINPUTVERSION
    } else if version > 0x0700 {
        DIERR_BETADIRECTINPUTVERSION
    } else {
        DI_OK
    }
}

fn device_call(vm: &mut Vm, interface: &'static str, method: &str, this: u32, argc: u32) -> Result<Option<Return>> {
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let wide = wide(interface);
    let Some((id, mut d)) = dev(vm, this)? else { return finish(vm, DIERR_NOTINITIALIZED, argc) };
    let result: u32 = match method {
        "GetCapabilities" => {
            let p = a(vm, 0)?;
            let size = r(vm, p)?;
            if size != 24 && size != 44 {
                DIERR_INVALIDPARAM
            } else {
                let (axes, buttons, povs) = d.counts();
                // DIDC_ATTACHED 1, DIDC_POLLEDDEVICE 2 for controllers, DIDC_EMULATED for none
                let flags = 1 | if matches!(d.kind, DevKind::Joystick(_)) { 2 } else { 0 };
                let mut b: Vec<u8> = [size, flags, d.dev_type(), axes, buttons, povs].iter().flat_map(|v| v.to_le_bytes()).collect();
                b.resize(size as usize, 0);
                write(vm, p, &b)?;
                DI_OK
            }
        }
        "EnumObjects" => {
            let (callback, context, flags) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            let size = if wide { 576 } else { 316 };
            let buf = guest::esp(vm)?.wrapping_sub(0x1000) & !15;
            // DIDFT_ALL 0, or a mask of types (DIDFT_AXIS/BUTTON/POV) and instance
            let list: Vec<(Obj, u32)> = d.objs.iter().enumerate().filter(|(_, o)| flags & 0x1f == 0 || o.ty & flags & 0x1f != 0).map(|(i, o)| {
                let ofs = match &d.format {
                    Some((_, map)) => map.iter().find(|m| m.object == Some(i)).map_or(o.ofs, |m| m.ofs),
                    None => o.ofs,
                };
                (o.clone(), ofs)
            }).collect();
            for (o, ofs) in list {
                write(vm, buf, &object_instance(&o, ofs, wide, size))?;
                match guest::call_regs(vm, callback, &[buf, context], &[])? {
                    Return::Value(0) => break,
                    Return::Value(_) => {}
                    unwound => return Ok(Some(unwound)),
                }
            }
            DI_OK
        }
        "GetObjectInfo" => {
            let (p, obj, how) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            let size = r(vm, p)?;
            match find_object(&d, obj, how) {
                Ok(Some(i)) => {
                    let o = d.objs[i].clone();
                    let ofs = d.format.as_ref().and_then(|(_, m)| m.iter().find(|m| m.object == Some(i)).map(|m| m.ofs)).unwrap_or(o.ofs);
                    write(vm, p, &object_instance(&o, ofs, wide, size))?;
                    DI_OK
                }
                Ok(None) => DIERR_INVALIDPARAM,
                Err(e) => e,
            }
        }
        "GetDeviceInfo" => {
            let p = a(vm, 0)?;
            let size = r(vm, p)?;
            let b = device_instance(d.kind, d.level, wide, size);
            write(vm, p, &b)?;
            DI_OK
        }
        "SetDataFormat" => {
            if d.acquired {
                DIERR_ACQUIRED
            } else {
                let fp = a(vm, 0)?;
                match parse_format(vm, &d, fp)? {
                    Ok(f) => {
                        // DIDF_ABSAXIS 1 puts the mouse in absolute mode
                        let flags = r(vm, fp + 8)?;
                        if d.kind == DevKind::Mouse {
                            d.absolute = flags & 1 != 0;
                        }
                        d.format = Some(f);
                        d.action = false;
                        DI_OK
                    }
                    Err(e) => e,
                }
            }
        }
        "SetEventNotification" => {
            if d.acquired {
                DIERR_ACQUIRED
            } else {
                d.event = a(vm, 0)?;
                DI_OK
            }
        }
        "SetCooperativeLevel" => {
            let (hwnd, flags) = (a(vm, 0)?, a(vm, 1)?);
            // exactly one of EXCLUSIVE/NONEXCLUSIVE and one of FOREGROUND/BACKGROUND
            let ok = (flags & 3).count_ones() == 1 && (flags & 0xc).count_ones() == 1;
            if !ok || (flags & 4 != 0 && hwnd == 0) {
                DIERR_INVALIDPARAM
            } else if d.kind == DevKind::Keyboard && flags & 1 != 0 && flags & 8 != 0 {
                // exclusive background keyboard access is not allowed
                DIERR_UNSUPPORTED
            } else {
                d.coop = flags;
                DI_OK
            }
        }
        "Acquire" => {
            if d.format.is_none() {
                DIERR_INVALIDPARAM
            } else if d.coop & 4 != 0 && !super::window::host_focused(vm)? {
                // DISCL_FOREGROUND needs the game window to be active
                DIERR_OTHERAPPHASPRIO
            } else if d.acquired {
                1 // S_FALSE: already acquired
            } else {
                d.acquired = true;
                let raw = sample(vm, &d)?;
                if raw.len() == d.objs.len() {
                    for (i, o) in d.objs.iter().enumerate() {
                        if !matches!((d.kind, o.source), (DevKind::Mouse, Source::Axis(_))) {
                            d.last[i] = if matches!(o.source, Source::Axis(_)) && matches!(d.kind, DevKind::Joystick(_)) { scale(&d, i, raw[i]) } else { raw[i] };
                        }
                    }
                }
                DI_OK
            }
        }
        "Unacquire" => {
            if d.acquired {
                d.acquired = false;
                DI_OK
            } else {
                DI_NOEFFECT
            }
        }
        "Poll" => {
            if !d.acquired {
                DIERR_NOTACQUIRED
            } else {
                update(vm, &mut d)?;
                if matches!(d.kind, DevKind::Joystick(_)) { DI_OK } else { DI_NOEFFECT }
            }
        }
        "GetDeviceState" => {
            let (size, out) = (a(vm, 0)?, a(vm, 1)?);
            if !d.acquired {
                DIERR_NOTACQUIRED
            } else if d.format.as_ref().is_none_or(|f| f.0 != size) {
                DIERR_INVALIDPARAM
            } else if matches!(d.kind, DevKind::Joystick(i) if super::window::controller(vm, i)?.is_none()) {
                d.acquired = false;
                DIERR_INPUTLOST
            } else {
                // relative mouse axes report the motion since the previous read
                let values = update(vm, &mut d)?;
                let b = state_bytes(&d, &values);
                write(vm, out, &b)?;
                DI_OK
            }
        }
        "GetDeviceData" => {
            let (obj_size, out, count_p, flags) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?);
            let min = if d.level >= 8 { 20 } else { 16 };
            if !d.acquired {
                DIERR_NOTACQUIRED
            } else if d.buffer == 0 {
                DIERR_NOTBUFFERED
            } else if obj_size != 16 && obj_size < min {
                DIERR_INVALIDPARAM
            } else {
                update(vm, &mut d)?;
                let max = r(vm, count_p)?;
                let peek = flags & 1 != 0;
                let n = (max as usize).min(d.queue.len());
                if out != 0 {
                    for (k, e) in d.queue.iter().take(n).enumerate() {
                        let base = out + k as u32 * obj_size;
                        let words: &[u32] = if obj_size >= 20 { &e[..5] } else { &e[..4] };
                        for (j, v) in words.iter().enumerate() {
                            w(vm, base + j as u32 * 4, *v)?;
                        }
                    }
                }
                // a NULL buffer with INFINITE count flushes
                let removed = if out == 0 && max == u32::MAX { d.queue.len() } else { n };
                if !peek {
                    d.queue.drain(..removed);
                }
                w(vm, count_p, if out == 0 && max == u32::MAX { removed as u32 } else { n as u32 })?;
                let overflow = std::mem::take(&mut d.overflow);
                if overflow { DI_BUFFEROVERFLOW } else { DI_OK }
            }
        }
        "SetProperty" | "GetProperty" => {
            let (prop, header) = (a(vm, 0)?, a(vm, 1)?);
            property(vm, &mut d, method == "SetProperty", prop, header)?
        }
        "RunControlPanel" => DIERR_UNSUPPORTED,
        "Initialize" => {
            let (version, g) = (a(vm, 1)?, a(vm, 2)?);
            let check = version_check(d.level, version);
            if check != DI_OK {
                check
            } else {
                let g = read_guid(vm, g)?;
                match kind_of_guid(vm, &g)? {
                    Some(k) if k == d.kind => 1, // S_FALSE: already initialized
                    Some(_) => DIERR_ACQUIRED,
                    None => DIERR_DEVICENOTREG,
                }
            }
        }
        // force feedback: no actuators
        "CreateEffect" => {
            let out = a(vm, 2)?;
            if out != 0 {
                w(vm, out, 0)?;
            }
            DIERR_UNSUPPORTED
        }
        "EnumEffects" | "EnumCreatedEffectObjects" => DI_OK,
        "GetEffectInfo" => DIERR_DEVICENOTREG,
        "GetForceFeedbackState" | "SendForceFeedbackCommand" | "Escape" | "EnumEffectsInFile" | "WriteEffectToFile" => DIERR_UNSUPPORTED,
        "SendDeviceData" => {
            // keyboard LEDs and other output reports are not reachable
            if !d.acquired { DIERR_NOTACQUIRED } else { DIERR_UNSUPPORTED }
        }
        "BuildActionMap" | "SetActionMap" => {
            let (format, user, flags) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            let r_ = action_map(vm, &mut d, this, format, user, flags, method == "SetActionMap")?;
            put_dev(vm, id, d)?;
            return finish(vm, r_, argc);
        }
        "GetImageInfo" => {
            // DIDEVICEIMAGEINFOHEADER: no images for any device
            let p = a(vm, 0)?;
            let size = r(vm, p)?;
            if size != 36 {
                DIERR_INVALIDPARAM
            } else {
                for off in [8u32, 12, 16, 20, 28] {
                    w(vm, p + off, 0)?;
                }
                DIERR_NOTFOUND
            }
        }
        _ => DIERR_UNSUPPORTED,
    };
    put_dev(vm, id, d)?;
    finish(vm, result, argc)
}

/// DIPROP_* by the property's MAKEDIPROP value (a small integer GUID pointer).
fn property(vm: &mut Vm, d: &mut Device, set: bool, prop: u32, h: u32) -> Result<u32> {
    let (size, head, obj, how) = (r(vm, h)?, r(vm, h + 4)?, r(vm, h + 8)?, r(vm, h + 12)?);
    if head != 16 || prop >= 0x10000 {
        return Ok(DIERR_INVALIDPARAM);
    }
    let target = match find_object(d, obj, how) {
        Ok(t) => t,
        Err(e) => return Ok(e),
    };
    let dword = |vm: &mut Vm| r(vm, h + 16);
    let axes: Vec<usize> = match target {
        Some(i) => vec![i],
        None => (0..d.objs.len()).filter(|&i| d.objs[i].ty & DIDFT_AXIS != 0).collect(),
    };
    Ok(match (prop, set) {
        // DIPROP_BUFFERSIZE
        (1, true) => {
            if d.acquired {
                return Ok(DIERR_ACQUIRED);
            }
            d.buffer = dword(vm)?.min(1 << 16);
            d.queue.truncate(d.buffer as usize);
            DI_OK
        }
        (1, false) => {
            w(vm, h + 16, d.buffer)?;
            DI_OK
        }
        // DIPROP_AXISMODE: DIPROPAXISMODE_ABS 0, REL 1
        (2, true) => {
            if d.acquired {
                return Ok(DIERR_ACQUIRED);
            }
            d.absolute = dword(vm)? == 0;
            DI_OK
        }
        (2, false) => {
            w(vm, h + 16, u32::from(!d.absolute && d.kind == DevKind::Mouse))?;
            DI_OK
        }
        // DIPROP_GRANULARITY
        (3, false) => {
            let g = match target {
                Some(i) if d.kind == DevKind::Mouse && d.objs[i].guid == GUID_Z => 120,
                _ => 1,
            };
            w(vm, h + 16, g)?;
            DI_OK
        }
        // DIPROP_RANGE / DIPROP_LOGICALRANGE / DIPROP_PHYSICALRANGE
        (4, true) => {
            if size != 24 || d.acquired {
                return Ok(if d.acquired { DIERR_ACQUIRED } else { DIERR_INVALIDPARAM });
            }
            let (lo, hi) = (r(vm, h + 16)? as i32, r(vm, h + 20)? as i32);
            if !matches!(d.kind, DevKind::Joystick(_)) {
                return Ok(DIERR_UNSUPPORTED);
            }
            if lo >= hi {
                return Ok(DIERR_INVALIDPARAM);
            }
            for i in axes {
                d.range[i] = (lo, hi);
            }
            DI_OK
        }
        (4 | 18 | 19, false) => {
            let Some(&i) = axes.first() else { return Ok(DIERR_UNSUPPORTED) };
            let (lo, hi) = if d.kind == DevKind::Mouse { (i32::MIN, i32::MAX) } else if prop == 4 { d.range[i] } else { (-32768, 32767) };
            w(vm, h + 16, lo as u32)?;
            w(vm, h + 20, hi as u32)?;
            DI_OK
        }
        // DIPROP_DEADZONE / DIPROP_SATURATION in 0..10000
        (5 | 6, true) => {
            let v = dword(vm)?;
            if v > 10000 {
                return Ok(DIERR_INVALIDPARAM);
            }
            for i in axes {
                if prop == 5 { d.deadzone[i] = v } else { d.saturation[i] = v }
            }
            DI_OK
        }
        (5 | 6, false) => {
            let Some(&i) = axes.first() else { return Ok(DIERR_UNSUPPORTED) };
            w(vm, h + 16, if prop == 5 { d.deadzone[i] } else { d.saturation[i] })?;
            DI_OK
        }
        // DIPROP_FFGAIN, DIPROP_AUTOCENTER
        (7, true) => {
            d.gain = dword(vm)?.min(10000);
            DI_OK
        }
        (7, false) => {
            w(vm, h + 16, d.gain)?;
            DI_OK
        }
        (8, false) => {
            w(vm, h + 16, 0)?; // DIPROP_FFLOAD
            DI_OK
        }
        (9, true) => {
            d.autocenter = dword(vm)?;
            DI_OK
        }
        (9, false) => {
            w(vm, h + 16, d.autocenter)?;
            DI_OK
        }
        // DIPROP_CALIBRATIONMODE: DIPROPCALIBRATIONMODE_COOKED 0, RAW 1
        (10, true) => {
            d.calibrated = dword(vm)? == 0;
            DI_OK
        }
        (10, false) => {
            w(vm, h + 16, u32::from(!d.calibrated))?;
            DI_OK
        }
        // DIPROP_GUIDANDPATH: class GUID and device path
        (12, false) => {
            let class = guid(0x745a17a0, 0x74d3, 0x11d0, [0xb6, 0xfe, 0x00, 0xa0, 0xc9, 0x0f, 0x57, 0xda]);
            write(vm, h + 16, &class)?;
            let path: Vec<u8> = "\\\\?\\HID#VID_0000&PID_0001#CrySirror".encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect();
            write(vm, h + 32, &path)?;
            DI_OK
        }
        // DIPROP_INSTANCENAME, DIPROP_PRODUCTNAME, DIPROP_TYPENAME, DIPROP_KEYNAME, DIPROP_USERNAME
        (13 | 14 | 26 | 20 | 25, false) => {
            let text = match prop {
                20 => match target {
                    Some(i) => d.objs[i].name.clone(),
                    None => return Ok(DIERR_INVALIDPARAM),
                },
                25 => d.user.clone(),
                _ => names(d.kind).0.into(),
            };
            let mut b: Vec<u8> = text.encode_utf16().take(259).chain([0]).flat_map(|u| u.to_le_bytes()).collect();
            b.resize(520, 0);
            write(vm, h + 16, &b)?;
            if prop == 25 && d.user.is_empty() { DI_NOEFFECT } else { DI_OK }
        }
        (13 | 14, true) => DIERR_UNSUPPORTED,
        // DIPROP_JOYSTICKID
        (15, false) => {
            let n = match d.kind {
                DevKind::Joystick(i) => i as u32,
                _ => return Ok(DIERR_UNSUPPORTED),
            };
            w(vm, h + 16, n)?;
            DI_OK
        }
        // DIPROP_SCANCODE
        (23, false) => {
            let Some(i) = target else { return Ok(DIERR_INVALIDPARAM) };
            match d.objs[i].source {
                Source::Key(k) => {
                    let scan = (k as u32 & 0x7f) | if k & 0x80 != 0 { 0xe000 } else { 0 };
                    w(vm, h + 16, scan)?;
                    DI_OK
                }
                _ => DIERR_UNSUPPORTED,
            }
        }
        // DIPROP_VIDPID
        (24, false) => {
            if !matches!(d.kind, DevKind::Joystick(_)) {
                return Ok(DIERR_UNSUPPORTED);
            }
            w(vm, h + 16, 0x0001_0000)?;
            DI_OK
        }
        // DIPROP_APPDATA
        (22, true) => {
            let Some(i) = target else { return Ok(DIERR_INVALIDPARAM) };
            let v = dword(vm)?;
            if let Some((_, map)) = &mut d.format
                && let Some(m) = map.iter_mut().find(|m| m.object == Some(i))
            {
                m.app_data = v;
            }
            DI_OK
        }
        (22, false) => {
            let Some(i) = target else { return Ok(DIERR_INVALIDPARAM) };
            let v = d.format.as_ref().and_then(|(_, m)| m.iter().find(|m| m.object == Some(i)).map(|m| m.app_data)).unwrap_or(u32::MAX);
            w(vm, h + 16, v)?;
            DI_OK
        }
        // DIPROP_CALIBRATION, DIPROP_CPOINTS, DIPROP_GETPORTDISPLAYNAME and writes to read-only properties
        _ => DIERR_UNSUPPORTED,
    })
}

/// DIACTIONFORMAT action mapping for one device: DIKEYBOARD_* to keys,
/// DIMOUSE_* to mouse objects, and genre or "any" axes, buttons and POVs to
/// controller objects in order, axes preferring the hinted direction.
fn action_map(vm: &mut Vm, d: &mut Device, _this: u32, format: u32, user: u32, flags: u32, apply: bool) -> Result<u32> {
    let wide = d.wide;
    let (size, action_size, data_size, count, actions) = (r(vm, format)?, r(vm, format + 4)?, r(vm, format + 8)?, r(vm, format + 12)?, r(vm, format + 16)?);
    let expected = if wide { 588 } else { 328 };
    if size != expected || action_size != 40 || count > 4096 {
        return Ok(DIERR_INVALIDPARAM);
    }
    if apply && d.acquired {
        return Ok(DIERR_ACQUIRED);
    }
    let genre = r(vm, format + 36)?;
    let me = instance_guid(d.kind);
    let mut used = vec![false; d.objs.len()];
    let mut mapped = 0;
    let mut map = Vec::new();
    for i in 0..count {
        let at = actions + i * 40;
        let (app, semantic, aflags) = (r(vm, at)?, r(vm, at + 4)?, r(vm, at + 8)?);
        let how = r(vm, at + 36)?;
        let g = read_guid(vm, at + 16)?;
        let obj_id = r(vm, at + 32)?;
        // DIA_APPNOMAP 4: never mapped
        if aflags & 4 != 0 {
            continue;
        }
        let pick: Option<usize> = if how != 0 && g == me {
            // an earlier mapping (application, configuration or default) is kept
            d.objs.iter().position(|o| o.ty & 0x00ff_ffff == obj_id & 0x00ff_ffff)
        } else if how != 0 || (flags & 1 == 0 && g != [0; 16] && g != me) {
            None
        } else {
            let sem_genre = semantic >> 24;
            let kind = (semantic >> 9) & 3; // 1 axis, 2 button, 3 POV
            let index = semantic & 0xff;
            match (d.kind, sem_genre) {
                (DevKind::Keyboard, 0x81) => d.objs.iter().position(|o| o.source == Source::Key(index as usize)),
                (DevKind::Mouse, 0x82) => d.objs.iter().position(|o| o.ofs == index),
                (DevKind::Joystick(_), g_) if g_ == 0xff || g_ == genre >> 24 => {
                    let wanted = match kind {
                        1 => DIDFT_AXIS,
                        2 => DIDFT_BUTTON,
                        3 => DIDFT_POV,
                        _ => 0,
                    };
                    let hint = (semantic >> 15) & 0x1ff;
                    let prefer = match hint {
                        1 => Some(GUID_X),
                        2 => Some(GUID_Y),
                        3 => Some(GUID_Z),
                        4 => Some(GUID_RZ),
                        5 => Some(GUID_RX),
                        6 => Some(GUID_RY),
                        _ => None,
                    };
                    let free = |o: &(usize, &Obj)| !used[o.0] && o.1.ty & wanted != 0;
                    d.objs.iter().enumerate().filter(free).find(|(_, o)| prefer.is_some_and(|p| o.guid == p)).or_else(|| d.objs.iter().enumerate().find(free)).map(|(k, _)| k)
                }
                _ => None,
            }
        };
        match pick {
            Some(k) if !used[k] => {
                used[k] = true;
                mapped += 1;
                w(vm, at + 32, d.objs[k].ty & 0x00ff_ffff)?;
                write(vm, at + 16, &me)?;
                // DIAH_DEFAULT 0x20 for a new mapping
                if how == 0 {
                    w(vm, at + 36, 0x20)?;
                }
                map.push(Mapped { object: Some(k), ofs: i * 4, ty: d.objs[k].ty, app_data: app });
            }
            _ => {
                if how == 0 || g == me {
                    // DIAH_UNMAPPED
                    if g == me || how == 0 {
                        w(vm, at + 36, 0)?;
                    }
                }
            }
        }
    }
    if !apply {
        let _ = user;
        return Ok(if mapped == 0 { DI_NOEFFECT } else { DI_OK });
    }
    // SetActionMap: one DWORD per action; buffered data reports uAppData
    d.format = Some((data_size.max(count * 4), map));
    d.action = true;
    let buffer = r(vm, format + 40)?;
    if buffer != 0 {
        d.buffer = buffer;
    }
    let (lo, hi) = (r(vm, format + 44)? as i32, r(vm, format + 48)? as i32);
    if lo < hi && matches!(d.kind, DevKind::Joystick(_)) {
        d.range.iter_mut().for_each(|x| *x = (lo, hi));
    }
    if user != 0 {
        d.user = super::kernel::text(vm, crysirror_ruby::Value::Int(user.into()), wide).unwrap_or_default();
    }
    Ok(DI_OK)
}

/// EnumDevicesBySemantics(ptszUserName, lpdiActionFormat, callback, pvRef, dwFlags).
fn enum_by_semantics(vm: &mut Vm, interface: &'static str, argc: u32) -> Result<Option<Return>> {
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let (user, format, callback, context, flags) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?, a(vm, 4)?);
    let wide = wide(interface);
    let list = devices(vm)?;
    let mut usable = Vec::new();
    for k in list {
        // DIEDBSFL_ATTACHEDONLY 0, THISUSER 0x10, FORCEFEEDBACK 0x100, AVAILABLEDEVICES 0x1000
        if flags & 0x100 != 0 {
            continue;
        }
        let mut d = Device::new(k, 8, wide);
        let r_ = action_map(vm, &mut d, 0, format, user, 0, false)?;
        if r_ == DIERR_INVALIDPARAM {
            return finish(vm, DIERR_INVALIDPARAM, argc);
        }
        usable.push((k, r_ == DI_OK));
    }
    let total = usable.len();
    let buf = guest::esp(vm)?.wrapping_sub(0x1000) & !15;
    for (n, (k, mapped)) in usable.into_iter().enumerate() {
        write(vm, buf, &device_instance(k, 8, wide, if wide { 1100 } else { 580 }))?;
        let o = object(vm, device_interface(8, wide), Some(Kind::InputDevice(Box::new(Device::new(k, 8, wide)))), None)?;
        // DIEDBS_MAPPEDPRI1 1 when actions map, DIEDBS_RECENTDEVICE 0x10
        let f = if mapped { 1 } else { 0 };
        let r_ = guest::call_regs(vm, callback, &[buf, o, f, (total - n - 1) as u32, context], &[])?;
        release(vm, o)?;
        match r_ {
            Return::Value(0) => break,
            Return::Value(_) => {}
            unwound => return Ok(Some(unwound)),
        }
    }
    finish(vm, DI_OK, argc)
}

/// Stack arguments (excluding `this`).
fn argument_count(interface: &str, method: &str) -> u32 {
    let device = interface.starts_with("IDirectInputDevice");
    match method {
        "AddRef" | "Release" | "Acquire" | "Unacquire" | "Poll" => 0,
        "GetCapabilities" | "GetDeviceInfo" | "SetDataFormat" | "SetEventNotification" | "GetDeviceStatus"
        | "GetForceFeedbackState" | "SendForceFeedbackCommand" | "Escape" | "GetImageInfo" => 1,
        "QueryInterface" | "GetDeviceState" | "SetProperty" | "GetProperty" | "SetCooperativeLevel" | "GetEffectInfo" => 2,
        "RunControlPanel" => 2,
        "Initialize" => if device { 3 } else { 2 },
        "CreateDevice" | "EnumObjects" | "GetObjectInfo" | "FindDevice" | "EnumEffects" | "EnumCreatedEffectObjects"
        | "BuildActionMap" | "SetActionMap" => 3,
        "CreateDeviceEx" | "GetDeviceData" | "CreateEffect" | "SendDeviceData" | "EnumDevices" | "ConfigureDevices"
        | "EnumEffectsInFile" | "WriteEffectToFile" => 4,
        "EnumDevicesBySemantics" => 5,
        _ => 0,
    }
}

/// DirectInputCreateA/W/Ex and DirectInput8Create.
pub(super) fn create(vm: &mut Vm, name: &str, version: u32, iid: Option<Guid>, out: u32, outer: u32) -> Result<u32> {
    let level8 = name == "DirectInput8Create";
    let interface: &'static str = match (name, iid) {
        ("DirectInputCreateA", None) => "IDirectInput",
        ("DirectInputCreateW", None) => "IDirectInputW",
        (_, Some(g)) => match interface_of(&g) {
            Some(t) if t.starts_with("IDirectInput") && !t.starts_with("IDirectInputDevice") && (t.contains('8') == level8) => t,
            _ => return Ok(E_NOINTERFACE),
        },
        _ => return Ok(DIERR_INVALIDPARAM),
    };
    if out == 0 {
        return Ok(DIERR_INVALIDPARAM);
    }
    if outer != 0 {
        w(vm, out, 0)?;
        return Ok(DIERR_NOAGGREGATION);
    }
    let check = version_check(if level8 { 8 } else { 7 }, version);
    if check != DI_OK {
        w(vm, out, 0)?;
        return Ok(check);
    }
    let o = object(vm, interface, Some(Kind::Input), None)?;
    w(vm, out, o)?;
    Ok(DI_OK)
}

/// DllGetClassObject(rclsid, riid, ppv) of dinput8.dll.
pub(super) fn class_object(vm: &mut Vm, clsid: Guid, iid: Guid, out: u32) -> Result<u32> {
    if out == 0 {
        return Ok(E_POINTER);
    }
    if clsid != CLSID_DIRECTINPUT8 {
        w(vm, out, 0)?;
        return Ok(0x8004_0111); // CLASS_E_CLASSNOTAVAILABLE
    }
    if iid != IID_CLASS_FACTORY && iid != IID_UNKNOWN {
        w(vm, out, 0)?;
        return Ok(E_NOINTERFACE);
    }
    let o = object(vm, "IClassFactory", Some(Kind::Input), None)?;
    w(vm, out, o)?;
    Ok(DI_OK)
}

/// c_dfDIJoystick (GetdfDIJoystick): DIJOYSTATE with six axes, two
/// sliders, four POVs and 32 buttons, every entry optional.
pub(super) fn joystick_format(vm: &mut Vm) -> Result<u32> {
    if let Some(p) = state(vm)?.win32_ui.df_joystick {
        return Ok(p);
    }
    let guids = [GUID_X, GUID_Y, GUID_Z, GUID_RX, GUID_RY, GUID_RZ, guid(0xa36d02e4, 0xc9f3, 0x11cf, BFC7), GUID_POV];
    let table: Vec<u8> = guids.iter().flatten().copied().collect();
    let g = super::kernel::guest_alloc(vm, &table).map_err(|e| anyhow::anyhow!("data format ({e})"))?;
    let gp = |i: u32| g + i * 16;
    let opt_axis = DIDFT_OPTIONAL | DIDFT_AXIS | DIDFT_ANYINSTANCE;
    let mut objs: Vec<[u32; 4]> = (0..6).map(|i| [gp(i), i * 4, opt_axis, 0x100]).collect();
    objs.push([gp(6), 24, opt_axis, 0x100]);
    objs.push([gp(6), 28, opt_axis, 0x100]);
    for i in 0..4 {
        objs.push([gp(7), 32 + i * 4, DIDFT_OPTIONAL | DIDFT_POV | DIDFT_ANYINSTANCE, 0]);
    }
    for i in 0..32 {
        objs.push([0, 48 + i, DIDFT_OPTIONAL | DIDFT_BUTTON | DIDFT_ANYINSTANCE, 0]);
    }
    let list: Vec<u8> = objs.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    let lp = super::kernel::guest_alloc(vm, &list).map_err(|e| anyhow::anyhow!("data format ({e})"))?;
    let head: Vec<u8> = [24u32, 16, 1, 80, objs.len() as u32, lp].iter().flat_map(|v| v.to_le_bytes()).collect();
    let p = super::kernel::guest_alloc(vm, &head).map_err(|e| anyhow::anyhow!("data format ({e})"))?;
    state(vm)?.win32_ui.df_joystick = Some(p);
    Ok(p)
}

/// CoCreateInstance(CLSID_DirectInput[8]): an object the caller initializes.
pub(super) fn co_create(vm: &mut Vm, clsid: Guid, outer: u32, iid: Guid, out: u32) -> Result<u32> {
    if out == 0 {
        return Ok(E_POINTER);
    }
    if outer != 0 {
        w(vm, out, 0)?;
        return Ok(DIERR_NOAGGREGATION);
    }
    let eight = clsid == CLSID_DIRECTINPUT8;
    let target = match interface_of(&iid) {
        Some("IUnknown") => Some(if eight { "IDirectInput8A" } else { "IDirectInput" }),
        Some(t) if t.starts_with("IDirectInput") && !t.starts_with("IDirectInputDevice") && t.contains('8') == eight => Some(t),
        _ => None,
    };
    match target {
        Some(t) => {
            let o = object(vm, t, Some(Kind::Input), None)?;
            w(vm, out, o)?;
            Ok(DI_OK)
        }
        None => {
            w(vm, out, 0)?;
            Ok(E_NOINTERFACE)
        }
    }
}
