// SPDX-License-Identifier: MPL-2.0
//! Project files: `RPG_RT.ini`, the code page, case-insensitive resource
//! lookup across the game folder and the mounted Run Time Package, and cached
//! image decode with palette-slot transparency.
use anyhow::{Context, Result, bail};
use crysirror_core::{
    image_processing::RgbaImage,
    path::{Mount, VfsPath},
    service::ClientStorage,
    state::ClientId,
};
use crysirror_image::ImageSurface;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

static NEXT_IMAGE: AtomicU32 = AtomicU32::new(1);
pub fn next_image_id() -> u32 {
    NEXT_IMAGE.fetch_add(1, Ordering::Relaxed) & 0x3fff_ffff
}

/// Immutable decoded picture with a stable resource id.
pub struct Image {
    pub id: u32,
    pub surface: ImageSurface,
    pub pixels: Arc<RgbaImage>,
}
impl Image {
    pub fn new(client: ClientId, surface: ImageSurface) -> Result<Rc<Self>> {
        let pixels = Arc::new(RgbaImage::new(client, [surface.width, surface.height], surface.rgba.clone().into())?);
        Ok(Rc::new(Self { id: next_image_id(), surface, pixels }))
    }
    pub fn width(&self) -> u32 {
        self.surface.width
    }
    pub fn height(&self) -> u32 {
        self.surface.height
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.surface.width || y >= self.surface.height {
            return [0; 4];
        }
        let i = ((y * self.surface.width + x) * 4) as usize;
        self.surface.rgba[i..i + 4].try_into().unwrap()
    }
}

/// RPG_RT key-colours palette slot 0 for these folders; title, game over,
/// panorama and battle backgrounds are opaque.
pub fn keyed_folder(folder: &str) -> bool {
    !matches!(folder.to_ascii_lowercase().as_str(), "title" | "gameover" | "panorama" | "backdrop" | "frame")
}

pub struct Assets {
    pub client: ClientId,
    pub storage: Arc<dyn ClientStorage>,
    pub encoding: &'static encoding_rs::Encoding,
    /// Lower-case directory -> (lower-case stem or name -> actual relative path).
    index: RefCell<HashMap<String, HashMap<String, String>>>,
    images: RefCell<HashMap<(String, String, bool), Rc<Image>>>,
}

pub const IMAGE_EXT: &[&str] = &["png", "bmp", "xyz"];
pub const AUDIO_EXT: &[&str] = &["wav", "mid", "midi", "mp3", "ogg", "opus", "wma"];

impl Assets {
    pub fn new(client: ClientId, storage: Arc<dyn ClientStorage>, encoding: &'static encoding_rs::Encoding) -> Self {
        Self { client, storage, encoding, index: Default::default(), images: Default::default() }
    }
    pub fn decode(&self, bytes: &[u8]) -> String {
        self.encoding.decode_without_bom_handling(bytes).0.into_owned()
    }
    pub fn encode(&self, text: &str) -> Vec<u8> {
        self.encoding.encode(text).0.into_owned()
    }
    fn listing(&self, dir: &str) -> HashMap<String, String> {
        let key = dir.to_ascii_lowercase();
        if let Some(found) = self.index.borrow().get(&key) {
            return found.clone();
        }
        let mut map = HashMap::new();
        // The game folder wins over the RTP: both list through the same mount.
        if let Ok(names) = self.storage.list(Mount::Asset, dir) {
            for name in names {
                let lower = name.to_lowercase();
                let full = if dir.is_empty() { name.clone() } else { format!("{dir}/{name}") };
                if let Some((stem, _)) = lower.rsplit_once('.') {
                    map.entry(stem.to_owned()).or_insert_with(|| full.clone());
                }
                map.insert(lower, full);
            }
        }
        self.index.borrow_mut().insert(key, map.clone());
        map
    }
    /// Finds `folder/name` with any of `extensions`, ignoring case.
    pub fn find(&self, folder: &str, name: &str, extensions: &[&str]) -> Option<VfsPath> {
        let name = name.replace('\\', "/");
        if name.is_empty() || name.contains("..") {
            return None;
        }
        let (dir, file) = match name.rsplit_once('/') {
            Some((sub, file)) if folder.is_empty() => (sub.to_owned(), file.to_owned()),
            Some((sub, file)) => (format!("{folder}/{sub}"), file.to_owned()),
            None => (folder.to_owned(), name.clone()),
        };
        // Folder names themselves may differ in case.
        let dir = self.resolve_dir(&dir)?;
        let list = self.listing(&dir);
        let lower = file.to_lowercase();
        for ext in extensions {
            if let Some(p) = list.get(&format!("{lower}.{ext}")) {
                return VfsPath::new(Mount::Asset, p).ok();
            }
        }
        if let Some(p) = list.get(&lower) {
            return VfsPath::new(Mount::Asset, p).ok();
        }
        None
    }
    fn resolve_dir(&self, dir: &str) -> Option<String> {
        if dir.is_empty() {
            return Some(String::new());
        }
        let mut current = String::new();
        for part in dir.split('/') {
            let list = self.listing(&current);
            let actual = list.get(&part.to_lowercase())?.clone();
            current = actual;
        }
        Some(current)
    }
    pub fn read(&self, path: &VfsPath, limit: u64) -> Result<Vec<u8>> {
        let reader = self.storage.open_read(path)?;
        crysirror_resource::io::read_all(reader.as_ref(), limit)
    }
    pub fn read_file(&self, name: &str) -> Result<Vec<u8>> {
        let path = self.find("", name, &[]).with_context(|| format!("missing {name}"))?;
        self.read(&path, crate::lcf::MAX_FILE as u64)
    }
    /// Graphics in `folder`; `keyed` applies palette-slot-0 transparency.
    pub fn image(&self, folder: &str, name: &str, keyed: bool) -> Result<Rc<Image>> {
        let key = (folder.to_ascii_lowercase(), name.to_lowercase(), keyed);
        if let Some(i) = self.images.borrow().get(&key) {
            return Ok(i.clone());
        }
        let path = self.find(folder, name, IMAGE_EXT).with_context(|| format!("image {folder}/{name} not found"))?;
        let bytes = self.read(&path, 32 << 20)?;
        let surface = decode_image(&bytes, keyed).with_context(|| format!("decode {}", path.relative()))?;
        let image = Image::new(self.client, surface)?;
        let mut cache = self.images.borrow_mut();
        if cache.len() > 256 {
            cache.retain(|_, v| Rc::strong_count(v) > 1);
        }
        cache.insert(key, image.clone());
        Ok(image)
    }
    pub fn try_image(&self, folder: &str, name: &str) -> Option<Rc<Image>> {
        if name.is_empty() {
            return None;
        }
        match self.image(folder, name, keyed_folder(folder)) {
            Ok(i) => Some(i),
            Err(e) => {
                log::warn!("RPG Maker 2000/2003: {e:#}");
                None
            }
        }
    }
    pub fn audio(&self, folder: &str, name: &str) -> Option<VfsPath> {
        self.find(folder, name, AUDIO_EXT)
    }
    pub fn save_path(slot: i32) -> Result<VfsPath> {
        Ok(VfsPath::new(Mount::Save, &format!("Save{slot:02}.lsd"))?)
    }
    /// The player's own slot first, then an original save beside the game.
    pub fn read_save(&self, slot: i32) -> Option<Vec<u8>> {
        let own = Self::save_path(slot).ok()?;
        if self.storage.exists(&own) {
            return self.read(&own, crate::lcf::MAX_FILE as u64).ok();
        }
        let original = self.find("", &format!("Save{slot:02}.lsd"), &[])?;
        self.read(&original, crate::lcf::MAX_FILE as u64).ok()
    }
    pub fn write_save(&self, slot: i32, data: &[u8]) -> Result<()> {
        self.storage.write_atomic(&Self::save_path(slot)?, data)?;
        Ok(())
    }
}

pub fn decode_image(bytes: &[u8], keyed: bool) -> Result<ImageSurface> {
    if let Some(p) = crysirror_image::palette_decode::decode_paletted(bytes)? {
        return Ok(p.to_rgba(keyed.then_some(0)));
    }
    if bytes.starts_with(b"XYZ1") {
        bail!("invalid XYZ image");
    }
    Ok(crysirror_image::decode_standard(bytes)?)
}

/// `RPG_RT.ini` [RPG_RT] keys.
#[derive(Clone, Debug, Default)]
pub struct Ini {
    pub title: String,
    pub full_package: bool,
    pub encoding: Option<String>,
    pub map_tree: Option<String>,
    pub database: Option<String>,
    pub fonts: Vec<String>,
}
impl Ini {
    pub fn parse(bytes: &[u8], enc: &'static encoding_rs::Encoding) -> Self {
        let text = enc.decode_without_bom_handling(bytes).0;
        let mut ini = Ini::default();
        let mut section = String::new();
        for line in text.lines().map(str::trim) {
            if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = s.to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_owned());
            match (section.as_str(), k.as_str()) {
                ("rpg_rt", "gametitle") => ini.title = v,
                ("rpg_rt", "fullpackageflag") => ini.full_package = v == "1",
                ("easyrpg" | "rpg_rt", "encoding") => ini.encoding = Some(v),
                ("easyrpg", "fontname") | ("easyrpg", "font1") | ("easyrpg", "font2") => ini.fonts.push(v),
                _ => {}
            }
        }
        ini
    }
}

/// Windows code page names or numbers to an encoding.
pub fn encoding_for(name: &str) -> Option<&'static encoding_rs::Encoding> {
    let label = match name.trim() {
        "932" => "shift_jis",
        "936" => "gbk",
        "949" => "euc-kr",
        "950" => "big5",
        "874" => "windows-874",
        "1250" => "windows-1250",
        "1251" => "windows-1251",
        "1252" => "windows-1252",
        "1253" => "windows-1253",
        "1254" => "windows-1254",
        "1255" => "windows-1255",
        "1256" => "windows-1256",
        "1257" => "windows-1257",
        "1258" => "windows-1258",
        "65001" => "utf-8",
        other => other,
    };
    encoding_rs::Encoding::for_label(label.as_bytes())
}

/// Picks the code page that decodes the database strings without errors,
/// preferring Shift_JIS, the editor's original encoding.
pub fn guess_encoding(samples: &[&[u8]]) -> &'static encoding_rs::Encoding {
    let candidates = [
        encoding_rs::SHIFT_JIS,
        encoding_rs::UTF_8,
        encoding_rs::GBK,
        encoding_rs::BIG5,
        encoding_rs::EUC_KR,
        encoding_rs::WINDOWS_1252,
        encoding_rs::WINDOWS_1251,
    ];
    if samples.iter().all(|s| s.is_ascii()) {
        return encoding_rs::SHIFT_JIS;
    }
    for enc in candidates {
        if samples.iter().all(|s| enc.decode_without_bom_handling_and_without_replacement(s).is_some()) {
            return enc;
        }
    }
    encoding_rs::WINDOWS_1252
}
