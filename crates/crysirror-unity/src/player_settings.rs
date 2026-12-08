// SPDX-License-Identifier: MPL-2.0
use crate::{Reader, SerializedFile};
use anyhow::{Result, ensure};

/// Default standalone render dimensions in the PlayerSettings object of these
/// Windows player profiles. Older builds pack fewer Android flags into the
/// same four-byte aligned field group after the GUID.
pub fn screen_size(managers: &SerializedFile) -> Result<Option<[u32; 2]>> {
    let known = ["5.6.", "2017.4.", "2018.2.", "2019.4.", "2020.3."];
    if !known.iter().any(|p| managers.unity_version.starts_with(p)) {
        return Ok(None);
    }
    let Some(obj) = managers.objects.iter().find(|o| o.class_id == 129) else {
        return Ok(None);
    };
    ensure!(obj.size < 8 << 20, "oversized Unity PlayerSettings");
    let bytes = managers.bytes(obj)?;
    let mut r = Reader::new(&bytes);
    r.take(36)?; // GUID, aligned Android flags, orientation/device, ODR, accelerometer
    r.bytes()?; // companyName
    r.bytes()?; // productName
    r.pptr64()?; // defaultCursor
    r.take(8 + 16)?; // cursorHotspot, splash background color
    r.take(2)?; // show splash, show logo
    r.align()?;
    r.take(4 * 8 + 16 * 2)?; // splash animation/drawing settings and UV rects
    let logos = r.count(16)?;
    r.take(logos * 16)?; // sprite reference and duration
    for _ in 0..4 {
        r.pptr64()?;
    }
    let (width, height) = (r.i32()?, r.i32()?);
    if width == 0 || height == 0 {
        return Ok(None);
    }
    ensure!(
        width > 0 && height > 0,
        "negative Unity default render dimensions"
    );
    Ok(Some([width as u32, height as u32]))
}

/// Application properties alongside the build that supplies the managed assemblies.
#[cfg(feature = "player")]
pub(crate) struct ApplicationInfo {
    pub product: String,
    pub company: String,
    pub version: Option<String>,
    pub cloud_project: Option<String>,
    pub build_guid: Option<String>,
    pub pro_build: Option<bool>,
}

#[cfg(feature = "player")]
impl ApplicationInfo {
    pub fn read(
        managers: &SerializedFile,
        trees: &crate::TreeRegistry,
        product: &str,
        company: &str,
    ) -> Self {
        let settings = |class| {
            let info = managers.objects.iter().find(|obj| obj.class_id == class)?;
            if info.size > 8 << 20 {
                return None;
            }
            let tree = managers.tree(info).or_else(|| trees.lookup(class, None))?;
            tree.decode(&managers.bytes(info).ok()?).ok()
        };
        let player = settings(129);
        let build = settings(crate::class_id::BUILD_SETTINGS);
        Self {
            product: product.to_owned(),
            company: company.to_owned(),
            version: player
                .as_ref()
                .and_then(|p| p.string("bundleVersion"))
                .map(str::to_owned),
            cloud_project: player
                .as_ref()
                .and_then(|p| p.string("cloudProjectId"))
                .map(str::to_owned),
            build_guid: build
                .as_ref()
                .and_then(|b| b.fields("buildGUID"))
                .and_then(|f| {
                    let words = ["data[0]", "data[1]", "data[2]", "data[3]"]
                        .map(|key| f.int(key).map(|word| word as u32));
                    let [Some(a), Some(b), Some(c), Some(d)] = words else {
                        return None;
                    };
                    Some(guid_text([a, b, c, d]))
                }),
            pro_build: build.as_ref().and_then(|b| b.bool("hasPROVersion")),
        }
    }
}

#[cfg(feature = "player")]
fn guid_text(words: [u32; 4]) -> String {
    // UnityPlayer writes successive low nibbles of each serialized u32.
    let mut text = String::with_capacity(32);
    for word in words {
        for n in 0..8 {
            let nibble = ((word >> (4 * n)) & 15) as usize;
            text.push(b"0123456789abcdef"[nibble] as char);
        }
    }
    text
}
