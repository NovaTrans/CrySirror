// SPDX-License-Identifier: MPL-2.0
//! GDI objects and device contexts of the guest. Bitmaps are host memory
//! (device-dependent bitmaps) or guest memory (DIB sections, whose bits the
//! guest reads and writes directly). Raster operations evaluate the full
//! ROP3/ROP2 tables over 24-bit RGB pixels. Text uses a host font service.
use crate::virtual_memory::AddressSpace;
use std::collections::BTreeMap;

pub mod raster;
pub mod region;
pub mod text;
pub use raster::Surface;

type Result<T> = std::result::Result<T, u32>;
pub const CLR_INVALID: u32 = 0xffff_ffff;
const INVALID_PARAMETER: u32 = 87;
const INVALID_HANDLE: u32 = 6;

/// COLORREF 0x00BBGGRR to 0x00RRGGBB and back.
pub fn rgb(color: u32) -> u32 {
    (color & 0xff) << 16 | (color & 0xff00) | (color >> 16 & 0xff)
}
pub fn colorref(rgb: u32) -> u32 {
    (rgb & 0xff) << 16 | (rgb & 0xff00) | (rgb >> 16 & 0xff)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dc = 1,
    Region = 4,
    Bitmap = 5,
    Palette = 8,
    Font = 10,
    Brush = 16,
    Pen = 48,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFont {
    pub height: i32,
    pub width: i32,
    pub escapement: i32,
    pub orientation: i32,
    pub weight: i32,
    pub italic: u8,
    pub underline: u8,
    pub strike_out: u8,
    pub charset: u8,
    pub out_precision: u8,
    pub clip_precision: u8,
    pub quality: u8,
    pub pitch_and_family: u8,
    pub face: String,
}
impl LogFont {
    /// LOGFONTW (92 bytes) with a UTF-16 face name.
    pub fn to_bytes_w(&self) -> [u8; 92] {
        let mut b = [0u8; 92];
        b[..28].copy_from_slice(&self.to_bytes_a()[..28]);
        for (i, w) in self.face.encode_utf16().take(31).enumerate() {
            b[28 + i * 2..30 + i * 2].copy_from_slice(&w.to_le_bytes());
        }
        b
    }
    /// LOGFONTA (60 bytes) with a CP932 face name.
    pub fn to_bytes_a(&self) -> [u8; 60] {
        let mut b = [0u8; 60];
        for (i, v) in [self.height, self.width, self.escapement, self.orientation, self.weight].iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[20..28].copy_from_slice(&[
            self.italic, self.underline, self.strike_out, self.charset, self.out_precision,
            self.clip_precision, self.quality, self.pitch_and_family,
        ]);
        let face = crate::nls::cp932::encode(&self.face.encode_utf16().collect::<Vec<_>>());
        let n = face.len().min(31);
        b[28..28 + n].copy_from_slice(&face[..n]);
        b
    }
}

#[derive(Clone, Debug)]
pub enum Brush {
    Solid(u32),
    Null,
    Hatch(u32, u32),
    /// A copy of the pattern bitmap's pixels (8x8 or larger) as RGB.
    Pattern { width: u32, height: u32, pixels: Vec<u32> },
}

#[derive(Clone, Debug)]
pub struct Pen {
    pub style: u32,
    pub width: u32,
    pub color: u32,
}

#[derive(Clone, Debug)]
pub enum Store {
    Host(Vec<u8>),
    /// Guest address of the bits of a DIB section.
    Guest(u32),
}

/// A bitmap: `stride` bytes per row, rows bottom-up unless `top_down`.
#[derive(Clone, Debug)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub bpp: u16,
    pub planes: u16,
    pub stride: u32,
    pub top_down: bool,
    pub dib: bool,
    pub palette: Vec<u32>,
    pub masks: Option<[u32; 3]>,
    pub store: Store,
    pub selected: Option<u32>,
}

pub enum Object {
    Pen(Pen),
    Brush(Brush),
    Font(LogFont),
    Bitmap(Bitmap),
    Palette(Vec<[u8; 4]>),
    Region(region::Region),
    Dc(Dc),
}
impl Object {
    fn kind(&self) -> Kind {
        match self {
            Self::Pen(_) => Kind::Pen,
            Self::Brush(_) => Kind::Brush,
            Self::Font(_) => Kind::Font,
            Self::Bitmap(_) => Kind::Bitmap,
            Self::Palette(_) => Kind::Palette,
            Self::Region(_) => Kind::Region,
            Self::Dc(_) => Kind::Dc,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A memory DC drawing into its selected bitmap.
    Memory,
    /// A window's client (or whole window) surface, by HWND.
    Window(u32),
    Screen,
}

#[derive(Clone, Debug)]
pub struct Dc {
    pub target: Target,
    pub bitmap: u32,
    pub pen: u32,
    pub brush: u32,
    pub font: u32,
    pub palette: u32,
    pub text_color: u32,
    pub bk_color: u32,
    pub bk_mode: u32,
    pub rop2: u32,
    pub text_align: u32,
    pub brush_org: [i32; 2],
    pub position: [i32; 2],
    pub layout: u32,
    pub stretch_mode: u32,
    pub origin: [i32; 2],
    pub dc_brush: u32,
    pub dc_pen: u32,
    /// Clip region in device coordinates (SelectClipRgn), None for none.
    pub clip: Option<region::Region>,
}

/// Stock object indices for GetStockObject.
pub const WHITE_BRUSH: u32 = 0;
pub const BLACK_BRUSH: u32 = 4;
pub const NULL_BRUSH: u32 = 5;
pub const BLACK_PEN: u32 = 7;
pub const SYSTEM_FONT: u32 = 13;
pub const DEFAULT_PALETTE: u32 = 15;
pub const DC_BRUSH: u32 = 18;
pub const DC_PEN: u32 = 19;
const STOCK_FLAG: u32 = 0x0080_0000;

/// The 20 static colors of the default palette.
pub const DEFAULT_COLORS: [u32; 20] = [
    0x000000, 0x800000, 0x008000, 0x808000, 0x000080, 0x800080, 0x008080, 0xc0c0c0,
    0xc0dcc0, 0xa6caf0, 0xfffbf0, 0xa0a0a4, 0x808080, 0xff0000, 0x00ff00, 0xffff00,
    0x0000ff, 0xff00ff, 0x00ffff, 0xffffff,
];

pub struct Gdi {
    objects: BTreeMap<u32, Object>,
    next: u32,
    /// Per-window surfaces (HWND -> bitmap handle).
    surfaces: BTreeMap<u32, u32>,
    pub screen: [u32; 2],
}

impl Default for Gdi {
    fn default() -> Self {
        let mut g = Self { objects: BTreeMap::new(), next: 0, surfaces: BTreeMap::new(), screen: [1920, 1080] };
        let stock: [(u32, Object); 19] = [
            (0, Object::Brush(Brush::Solid(0xffffff))),
            (1, Object::Brush(Brush::Solid(0xc0c0c0))),
            (2, Object::Brush(Brush::Solid(0x808080))),
            (3, Object::Brush(Brush::Solid(0x404040))),
            (4, Object::Brush(Brush::Solid(0x000000))),
            (5, Object::Brush(Brush::Null)),
            (6, Object::Pen(Pen { style: 0, width: 1, color: 0xffffff })),
            (7, Object::Pen(Pen { style: 0, width: 1, color: 0 })),
            (8, Object::Pen(Pen { style: 5, width: 1, color: 0 })),
            (10, Object::Font(stock_font("Terminal", 12, 8, 0x31, 255))),
            (11, Object::Font(stock_font("Courier", 12, 9, 0x31, 0))),
            (12, Object::Font(stock_font("MS Sans Serif", 12, 9, 0x22, 0))),
            (13, Object::Font(stock_font("System", 16, 7, 0x22, 128))),
            (14, Object::Font(stock_font("System", 16, 7, 0x22, 128))),
            (15, Object::Palette(DEFAULT_COLORS.iter().map(|c| { let [_, r, g, b] = c.to_be_bytes(); [r, g, b, 0] }).collect())),
            (16, Object::Font(stock_font("FixedSys", 16, 8, 0x31, 128))),
            (17, Object::Font(stock_font("MS UI Gothic", -12, 0, 0x22, 128))),
            (18, Object::Brush(Brush::Solid(0xffffff))),
            (19, Object::Pen(Pen { style: 0, width: 1, color: 0 })),
        ];
        for (i, o) in stock {
            let kind = o.kind() as u32;
            g.objects.insert(STOCK_FLAG | kind << 16 | i, o);
        }
        g
    }
}

fn stock_font(face: &str, height: i32, width: i32, family: u8, charset: u8) -> LogFont {
    LogFont {
        height, width, escapement: 0, orientation: 0, weight: 400, italic: 0, underline: 0,
        strike_out: 0, charset, out_precision: 0, clip_precision: 0, quality: 0,
        pitch_and_family: family, face: face.into(),
    }
}

impl Gdi {
    pub fn stock(&self, index: u32) -> Result<u32> {
        self.objects
            .keys()
            .find(|&&h| h & STOCK_FLAG != 0 && h & 0xffff == index)
            .copied()
            .ok_or(INVALID_PARAMETER)
    }
    fn is_stock(h: u32) -> bool {
        h & STOCK_FLAG != 0
    }

    pub fn insert(&mut self, o: Object) -> Result<u32> {
        if self.objects.len() >= 10_000 {
            return Err(8); // the default per-process GDI handle quota
        }
        loop {
            self.next = (self.next + 1) & 0xffff;
            let h = (o.kind() as u32) << 16 | self.next | 0x0100_0000;
            if self.next != 0 && !self.objects.contains_key(&h) {
                self.objects.insert(h, o);
                return Ok(h);
            }
        }
    }
    /// Live objects, stock objects included (GetGuiResources).
    pub fn count(&self) -> usize {
        self.objects.len()
    }
    pub fn get(&self, h: u32) -> Option<&Object> {
        self.objects.get(&h)
    }
    pub fn get_mut(&mut self, h: u32) -> Option<&mut Object> {
        self.objects.get_mut(&h)
    }
    pub fn kind(&self, h: u32) -> Option<Kind> {
        self.objects.get(&h).map(Object::kind)
    }
    pub fn dc(&self, h: u32) -> Result<&Dc> {
        match self.objects.get(&h) {
            Some(Object::Dc(dc)) => Ok(dc),
            _ => Err(INVALID_HANDLE),
        }
    }
    pub fn dc_mut(&mut self, h: u32) -> Result<&mut Dc> {
        match self.objects.get_mut(&h) {
            Some(Object::Dc(dc)) => Ok(dc),
            _ => Err(INVALID_HANDLE),
        }
    }
    pub fn bitmap(&self, h: u32) -> Result<&Bitmap> {
        match self.objects.get(&h) {
            Some(Object::Bitmap(b)) => Ok(b),
            _ => Err(INVALID_HANDLE),
        }
    }
    pub fn bitmap_mut(&mut self, h: u32) -> Result<&mut Bitmap> {
        match self.objects.get_mut(&h) {
            Some(Object::Bitmap(b)) => Ok(b),
            _ => Err(INVALID_HANDLE),
        }
    }

    pub fn create_bitmap(&mut self, width: u32, height: u32, bpp: u16, bits: Option<&[u8]>) -> Result<u32> {
        if width > 32767 || height > 32767 || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
            return Err(INVALID_PARAMETER);
        }
        // DDB rows are WORD aligned.
        let stride = (width * u32::from(bpp)).div_ceil(16) * 2;
        let size = stride as usize * height as usize;
        if size > 256 << 20 {
            return Err(8);
        }
        let mut data = vec![0u8; size];
        if let Some(bits) = bits {
            let n = bits.len().min(size);
            data[..n].copy_from_slice(&bits[..n]);
        }
        let palette = if bpp == 1 { vec![0, 0xffffff] } else { Vec::new() };
        self.insert(Object::Bitmap(Bitmap {
            width, height, bpp, planes: 1, stride, top_down: true, dib: false, palette,
            masks: None, store: Store::Host(data), selected: None,
        }))
    }

    pub fn create_dc(&mut self, target: Target) -> Result<u32> {
        let bitmap = match target {
            // Each memory DC starts with its own 1x1 monochrome bitmap.
            Target::Memory => self.create_bitmap(1, 1, 1, None)?,
            _ => 0,
        };
        let dc = Dc {
            target,
            bitmap,
            pen: self.stock(BLACK_PEN)?,
            brush: self.stock(WHITE_BRUSH)?,
            font: self.stock(SYSTEM_FONT)?,
            palette: self.stock(DEFAULT_PALETTE)?,
            text_color: 0,
            bk_color: 0xffffff,
            bk_mode: 2,
            rop2: 13,
            text_align: 0,
            brush_org: [0, 0],
            position: [0, 0],
            layout: 0,
            stretch_mode: 1,
            origin: [0, 0],
            dc_brush: 0xffffff,
            dc_pen: 0,
            clip: None,
        };
        let h = self.insert(Object::Dc(dc))?;
        if bitmap != 0 {
            self.bitmap_mut(bitmap)?.selected = Some(h);
        }
        Ok(h)
    }

    pub fn delete_dc(&mut self, h: u32) -> Result<()> {
        let dc = self.dc(h)?.clone();
        self.objects.remove(&h);
        if dc.bitmap != 0 && let Ok(b) = self.bitmap_mut(dc.bitmap) {
            b.selected = None;
            // The default monochrome bitmap belongs to the DC.
            if b.width == 1 && b.height == 1 && b.bpp == 1 && !b.dib {
                self.objects.remove(&dc.bitmap);
            }
        }
        Ok(())
    }

    /// DeleteObject: stock objects succeed without effect; a bitmap still
    /// selected into a DC is not deleted.
    pub fn delete_object(&mut self, h: u32, mem: &mut AddressSpace) -> Result<()> {
        if Self::is_stock(h) {
            return if self.objects.contains_key(&h) { Ok(()) } else { Err(INVALID_HANDLE) };
        }
        match self.objects.get(&h) {
            None | Some(Object::Dc(_)) => Err(INVALID_HANDLE),
            Some(Object::Bitmap(b)) if b.selected.is_some() => Err(INVALID_PARAMETER),
            Some(Object::Bitmap(b)) => {
                if let Store::Guest(addr) = b.store {
                    let _ = mem.free(addr, 0, 0x8000);
                }
                self.objects.remove(&h);
                Ok(())
            }
            Some(_) => {
                // Objects selected into a DC stay usable until deselected.
                let selected = self.objects.values().any(|o| matches!(o, Object::Dc(d) if d.pen == h || d.brush == h || d.font == h || d.palette == h));
                if !selected {
                    self.objects.remove(&h);
                }
                Ok(())
            }
        }
    }

    /// SelectObject: returns the previous object of the same kind; a
    /// region selection returns SIMPLEREGION (2).
    pub fn select(&mut self, hdc: u32, h: u32) -> Result<u32> {
        let kind = self.kind(h).ok_or(INVALID_HANDLE)?;
        let dc = self.dc(hdc)?.clone();
        match kind {
            Kind::Pen => Ok(std::mem::replace(&mut self.dc_mut(hdc)?.pen, h)),
            Kind::Brush => Ok(std::mem::replace(&mut self.dc_mut(hdc)?.brush, h)),
            Kind::Font => Ok(std::mem::replace(&mut self.dc_mut(hdc)?.font, h)),
            Kind::Region => Ok(2),
            Kind::Bitmap => {
                if dc.target != Target::Memory {
                    return Err(INVALID_PARAMETER);
                }
                let b = self.bitmap(h)?;
                if b.selected.is_some_and(|s| s != hdc) {
                    return Err(INVALID_PARAMETER);
                }
                let previous = dc.bitmap;
                if let Ok(p) = self.bitmap_mut(previous) {
                    p.selected = None;
                }
                self.bitmap_mut(h)?.selected = Some(hdc);
                self.dc_mut(hdc)?.bitmap = h;
                Ok(previous)
            }
            _ => Err(INVALID_PARAMETER),
        }
    }

    /// The bitmap a DC draws into, creating a window surface on demand.
    pub fn target_bitmap(&mut self, hdc: u32, window_size: impl FnOnce(u32) -> [u32; 2]) -> Result<u32> {
        let dc = self.dc(hdc)?.clone();
        match dc.target {
            Target::Memory => Ok(dc.bitmap),
            Target::Window(hwnd) => {
                let size = window_size(hwnd);
                if let Some(&b) = self.surfaces.get(&hwnd) {
                    let current = self.bitmap(b)?;
                    if [current.width, current.height] == size {
                        return Ok(b);
                    }
                    self.objects.remove(&b);
                }
                let [w, h] = size;
                let b = self.create_bitmap(w.max(1), h.max(1), 32, None)?;
                self.surfaces.insert(hwnd, b);
                Ok(b)
            }
            Target::Screen => {
                if let Some(&b) = self.surfaces.get(&0) {
                    return Ok(b);
                }
                let b = self.create_bitmap(self.screen[0], self.screen[1], 32, None)?;
                self.surfaces.insert(0, b);
                Ok(b)
            }
        }
    }

    /// The surface bitmap of a window (0: the screen), when one exists.
    pub fn surface(&self, hwnd: u32) -> Option<u32> {
        self.surfaces.get(&hwnd).copied()
    }

    pub fn drop_window(&mut self, hwnd: u32) {
        if let Some(b) = self.surfaces.remove(&hwnd) {
            self.objects.remove(&b);
        }
    }

    /// Current brush color for a DC brush selection.
    pub fn brush_of(&self, hdc: u32) -> Result<Brush> {
        let dc = self.dc(hdc)?;
        if Self::is_stock(dc.brush) && dc.brush & 0xffff == DC_BRUSH {
            return Ok(Brush::Solid(rgb(dc.dc_brush)));
        }
        match self.objects.get(&dc.brush) {
            Some(Object::Brush(b)) => Ok(b.clone()),
            _ => Ok(Brush::Null),
        }
    }
    pub fn pen_of(&self, hdc: u32) -> Result<Pen> {
        let dc = self.dc(hdc)?;
        if Self::is_stock(dc.pen) && dc.pen & 0xffff == DC_PEN {
            return Ok(Pen { style: 0, width: 1, color: rgb(dc.dc_pen) });
        }
        match self.objects.get(&dc.pen) {
            Some(Object::Pen(p)) => Ok(p.clone()),
            _ => Ok(Pen { style: 5, width: 1, color: 0 }),
        }
    }
    pub fn font_of(&self, hdc: u32) -> Result<LogFont> {
        match self.objects.get(&self.dc(hdc)?.font) {
            Some(Object::Font(f)) => Ok(f.clone()),
            _ => Err(INVALID_HANDLE),
        }
    }

    /// GetObject output bytes for a handle and requested size.
    pub fn object_bytes(&self, h: u32) -> Result<Vec<u8>> {
        Ok(match self.objects.get(&h).ok_or(INVALID_HANDLE)? {
            Object::Pen(p) => {
                let mut b = vec![0u8; 16];
                b[..4].copy_from_slice(&p.style.to_le_bytes());
                b[4..8].copy_from_slice(&p.width.to_le_bytes());
                b[12..16].copy_from_slice(&colorref(p.color).to_le_bytes());
                b
            }
            Object::Brush(br) => {
                let (style, color, hatch) = match br {
                    Brush::Solid(c) => (0, colorref(*c), 0),
                    Brush::Null => (1, 0, 0),
                    Brush::Hatch(s, c) => (2, colorref(*c), *s),
                    Brush::Pattern { .. } => (3, 0, 0),
                };
                [style, color, hatch].iter().flat_map(|v: &u32| v.to_le_bytes()).collect()
            }
            Object::Font(f) => f.to_bytes_a().to_vec(),
            Object::Palette(p) => (p.len() as u16).to_le_bytes().to_vec(),
            Object::Region(_) | Object::Dc(_) => return Err(INVALID_PARAMETER),
            Object::Bitmap(b) => {
                let mut out = vec![0u8; if b.dib { 84 } else { 24 }];
                out[4..8].copy_from_slice(&b.width.to_le_bytes());
                out[8..12].copy_from_slice(&b.height.to_le_bytes());
                out[12..16].copy_from_slice(&b.stride.to_le_bytes());
                out[16..18].copy_from_slice(&b.planes.to_le_bytes());
                out[18..20].copy_from_slice(&b.bpp.to_le_bytes());
                if let Store::Guest(addr) = b.store {
                    out[20..24].copy_from_slice(&addr.to_le_bytes());
                }
                if b.dib {
                    // DIBSECTION.dsBmih
                    out[24..28].copy_from_slice(&40u32.to_le_bytes());
                    out[28..32].copy_from_slice(&b.width.to_le_bytes());
                    let h = if b.top_down { -(b.height as i32) } else { b.height as i32 };
                    out[32..36].copy_from_slice(&h.to_le_bytes());
                    out[36..38].copy_from_slice(&1u16.to_le_bytes());
                    out[38..40].copy_from_slice(&b.bpp.to_le_bytes());
                    out[40..44].copy_from_slice(&u32::from(b.masks.is_some()).wrapping_mul(3).to_le_bytes());
                    out[44..48].copy_from_slice(&(b.stride * b.height).to_le_bytes());
                    out[56..60].copy_from_slice(&(b.palette.len() as u32).to_le_bytes());
                    if let Some(m) = b.masks {
                        for (i, v) in m.iter().enumerate() {
                            out[64 + i * 4..68 + i * 4].copy_from_slice(&v.to_le_bytes());
                        }
                    }
                }
                out
            }
        })
    }
}
