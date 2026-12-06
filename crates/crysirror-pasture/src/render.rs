// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Scene: `.tad` frames published as shared image resources and composed
//! through the shared scene commands.
//!
//! The native renderer is one D3D11 pipeline over the two shipped HLSL files
//! (`D3DCompileFromFile` at RVA `0x5b40`, the `vs_5_0`/`ps_5_0` literals in
//! `0x5bf0`). Its pixel shader is `color * Texture.Sample(...)` — a texture
//! modulated by one colour — and its vertex shader is a 2D pass-through: the
//! `matFinal` matrix is unused and the `RedLevel`/`BlueLevel` heat tint is
//! overwritten by `output.color = input.color`, so that tint path is dead code
//! in the shipped program. There is no projection, no 3D and no other draw
//! family to reproduce, which is why the port composes with shared scene
//! commands instead of shipping shaders:
//!
//! * a `.tad` segment, decoded by [`crate::image`], is read through the client's
//!   asset mount and published once as a client-scoped image resource
//!   ([`HostServices::upload_rgba`]); the frame is then a [`Visual::Sprite`]
//!   whose `tint` is the pixel shader's `color` factor;
//! * text is formatted with the recorded `wsprintfW` conversions, wrapped at a
//!   fixed width with the shared simple layout, and published as
//!   [`Visual::Text`] under [`SIMPLE_TEXT_LAYOUT`];
//! * every draw names the native site it came from, and a site outside the
//!   recovered tables fails by name rather than drawing nothing;
//! * the whole frame is one [`Command`] batch ([`Scene::finish`]), which is what
//!   the native tick does: one `WM_TIMER` dispatch repaints the client.
//!
//! Nothing here uploads a composed native canvas and nothing here compiles a
//! private shader.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{HostServices, SIMPLE_TEXT_LAYOUT, TextMeasurement};
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode};

use crate::text::PeImage;

/// Native face of the text path: `SimHei` at `Regular` weight, created through
/// DWrite at RVA `0x45f4` (also `0x1ed90`, `0x3d1a0`).
///
/// The native handle identity is not preserved: the face is resolved against the
/// host's published font catalogue and the shared shaper supplies the metrics.
pub const NATIVE_FACE: &str = "SimHei";

/// Alias used when the host publishes no [`NATIVE_FACE`] face. The substitution
/// is logged on the client, never silent, and no metric is invented: the step
/// and the advances still come from the shared layout.
pub const FALLBACK_FACE: &str = "default";

/// One `wsprintfW` text-draw site this leaf ports (`docs/native-api/pasture.md`
/// §4.3): `DAY   %d` `0x24e33`, `Pt  x%d    ->   %d` `0x1f910`, ` %d%%`
/// `0x1dfc5`, `DATA  %d  -AUTOSAVE-` `0x24270`.
///
/// The rows are the draw *dispatch* set of this module, not a second behaviour
/// census: the inventory stays with the `BEHAVIOURS` table of the rules leaf.
pub const TEXT_SITES: &[TextSite] = &[
    TextSite {
        name: "wsprintf-day",
        rva: 0x24e33,
    },
    TextSite {
        name: "wsprintf-pointer",
        rva: 0x1f910,
    },
    TextSite {
        name: "wsprintf-percent",
        rva: 0x1dfc5,
    },
    TextSite {
        name: "wsprintf-data",
        rva: 0x24270,
    },
];

/// One recorded `wsprintfW` text-draw site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSite {
    /// Behaviour name used by the port's diagnostics.
    pub name: &'static str,
    /// RVA of the `wsprintfW` call site.
    pub rva: u32,
}

/// Resolve one recorded text-draw site, so a draw attributed to an unported site
/// fails by name instead of printing under a guessed format.
pub fn text_site(rva: u32) -> Result<&'static TextSite> {
    TEXT_SITES
        .iter()
        .find(|site| site.rva == rva)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture text draw behaviour at RVA {rva:#x} has no ported path: \
                 it is not one of the recorded wsprintfW draw sites"
            )
        })
}

/// One `wsprintfW` argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatArg<'a> {
    /// `%d`
    Int(i32),
    /// `%s`
    Text(&'a str),
}

/// Format one recorded `wsprintfW` site string.
///
/// The pool carries `%d`, `%s` and `%%` only (§4.3 of
/// `docs/native-api/pasture.md`): `%d` is a signed decimal, `%s` the next string
/// argument and `%%` one literal percent. Arguments the format does not consume
/// are ignored, as `wsprintfW` ignores them. Any other conversion, a missing
/// argument or a trailing `%` fails by name instead of printing the specifier.
pub fn format_site(format: &str, args: &[FormatArg<'_>]) -> Result<String> {
    let mut out = String::with_capacity(format.len() + 16);
    let mut next = 0usize;
    let mut units = format.chars();
    while let Some(unit) = units.next() {
        if unit != '%' {
            out.push(unit);
            continue;
        }
        let Some(conversion) = units.next() else {
            bail!("wsprintfW format {format:?} ends with a bare '%'");
        };
        match conversion {
            '%' => out.push('%'),
            'd' => {
                let Some(FormatArg::Int(value)) = args.get(next).copied() else {
                    bail!(
                        "wsprintfW format {format:?} wants an integer for conversion {} \
                         but argument {} is missing or not one",
                        next + 1,
                        next + 1
                    );
                };
                out.push_str(&value.to_string());
                next += 1;
            }
            's' => {
                let Some(FormatArg::Text(value)) = args.get(next).copied() else {
                    bail!(
                        "wsprintfW format {format:?} wants a string for conversion {} \
                         but argument {} is missing or not one",
                        next + 1,
                        next + 1
                    );
                };
                out.push_str(value);
                next += 1;
            }
            other => bail!(
                "wsprintfW conversion '%{other}' in format {format:?} is not one of the \
                 recorded pool conversions (%d, %s, %%)"
            ),
        }
    }
    Ok(out)
}

/// Style of one fixed-width text block.
///
/// The pool carries no control code and no line break, so every break in the
/// native window comes from the fixed box the text is drawn into: `width` is the
/// wrap width and `size_px` the face size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextStyle {
    /// Client-pixel box; only `x`, `y` and `width` drive the wrap.
    pub bounds: Rect,
    /// Face size in pixels.
    pub size_px: u16,
    /// Straight-alpha colour handed to the shared shaper.
    pub color: Color,
}

/// Split one formatted message into the lines a fixed-width box shows.
///
/// The advances come from the shared simple layout
/// ([`TextMeasurement::position_simple`]), not from a local width table: one
/// shared layout pass places every character, and this function only decides
/// where the box no longer fits. Characters are the break unit because the pool
/// census shows no word separator the native code could have honoured.
pub fn wrap_fixed_width(
    layout: &dyn TextMeasurement,
    font: &str,
    style: &TextStyle,
    text: &str,
) -> Result<Vec<String>> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let characters: Vec<char> = text.chars().collect();
    let placements = layout.position_simple(font, style.size_px, text)?;
    ensure!(
        placements.len() == characters.len(),
        "shared layout placed {} of {} characters of one fixed-width message",
        placements.len(),
        characters.len()
    );
    let extent = layout.measure_simple(font, f32::from(style.size_px), text)?;
    let limit = style.bounds.width as f32;
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut origin = placements[0].baseline[0];
    for (index, placement) in placements.iter().enumerate() {
        let right = placements
            .get(index + 1)
            .map_or(extent.advance, |next| next.baseline[0])
            - origin;
        if index > start && right > limit {
            lines.push(characters[start..index].iter().collect::<String>());
            start = index;
            origin = placement.baseline[0];
        }
    }
    if start < characters.len() {
        lines.push(characters[start..].iter().collect::<String>());
    }
    Ok(lines)
}

/// One native draw call.
///
/// Every variant carries the RVA it came from: the port addresses native assets
/// and call sites by RVA throughout, and attributing a draw to a site the port
/// does not implement is the failure this type exists to catch.
#[derive(Clone, Debug)]
pub enum NativeDraw<'a> {
    /// Show one segment of a `.tad` container (native upload and segment select
    /// `0x6240`–`0x64c0`; the two text sites are not interchangeable with it).
    Frame {
        /// RVA of the `pic\*.tad` path literal the native loader uses.
        site: u32,
        /// Segment index inside that container (`[SetTex2S] idx OOR`).
        segment: usize,
        /// Client-pixel destination; native coordinates are client pixels and
        /// the vertex shader applies no projection.
        dest: Rect,
        /// The pixel shader's `color` factor.
        tint: Color,
    },
    /// Draw one fixed-width message through a recorded `wsprintfW` site.
    Text {
        /// RVA of the `wsprintfW` call site ([`TEXT_SITES`]).
        site: u32,
        /// The site's original format string.
        format: &'a str,
        /// The values the site substitutes.
        args: &'a [FormatArg<'a>],
        /// Fixed box, face size and colour.
        style: &'a TextStyle,
    },
}

/// One `pic\*.tad` path literal and the RVA that stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PicLiteral {
    /// RVA of the literal, which is the native load site's identifier.
    pub rva: u32,
    /// The literal path, in the native `pic\…/*.tad` spelling.
    pub path: String,
}

/// The recovered `pic\*.tad` path literals of the reference build, keyed by the
/// RVA of the literal.
///
/// `docs/native-api/pasture.md` §4.2 counts 209 literals in `.rdata`
/// (`0x5096c`–`0x523f0` and `0x76348`–`0x766c0`) against 210 installed `.tad`
/// files, of which only `pic\hframe\34.tad` has no literal. As with the text
/// pool, the literals are never copied into this repository: the table is
/// rebuilt from the user's own `game.exe`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PicTable {
    entries: Vec<PicLiteral>,
}

impl PicTable {
    /// Rebuild the table from the `.rdata` string pool of `game.exe`.
    ///
    /// A literal is a NUL-terminated UTF-16LE ASCII run that starts at `pic\`
    /// and ends at `.tad`; its id is the RVA of its first unit. Entries are
    /// ordered by RVA, so lookup and iteration are deterministic.
    pub fn scan(exe_bytes: &[u8]) -> Result<Self> {
        let image = PeImage::parse(exe_bytes)?;
        let (base, data) = image.section_data(exe_bytes, ".rdata")?;
        let mut entries = Vec::new();
        let mut at = 0usize;
        while at + 2 <= data.len() {
            // A literal starts on a `p` unit; anything else cannot open one.
            if data[at] != b'p' || data[at + 1] != 0 {
                at += 2;
                continue;
            }
            let Some((text, end)) = take_wide_string(data, at) else {
                at += 2;
                continue;
            };
            if text.starts_with("pic\\") && text.ends_with(".tad") {
                entries.push(PicLiteral {
                    rva: base
                        .checked_add(u32::try_from(at).context("pic literal offset")?)
                        .context("pic literal RVA overflow")?,
                    path: text,
                });
            }
            at = end;
        }
        ensure!(
            !entries.is_empty(),
            "game.exe .rdata carries no `pic\\*.tad` literal: not a supported Pasture title archive"
        );
        entries.sort_by_key(|entry| entry.rva);
        if let Some(pair) = entries.windows(2).find(|pair| pair[0].rva == pair[1].rva) {
            bail!("duplicate pic literal RVA {:#x}", pair[0].rva);
        }
        Ok(Self { entries })
    }

    /// Literals in the table, ordered by RVA.
    pub fn entries(&self) -> &[PicLiteral] {
        &self.entries
    }

    /// Whether the table holds no literal at all.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Resolve one native load site to the path it loads.
    ///
    /// An RVA outside the recovered literals is a draw behaviour the port does
    /// not implement, so it fails by name instead of drawing nothing.
    pub fn path(&self, rva: u32) -> Result<&str> {
        self.entries
            .binary_search_by_key(&rva, |entry| entry.rva)
            .map(|index| self.entries[index].path.as_str())
            .map_err(|_| {
                anyhow::anyhow!(
                    "Pasture draw behaviour at RVA {rva:#x} has no ported path: \
                     .rdata stores no `pic\\*.tad` literal there"
                )
            })
    }
}

/// Read one NUL-terminated UTF-16LE ASCII run, returning it and the offset just
/// past its terminator.
fn take_wide_string(data: &[u8], start: usize) -> Option<(String, usize)> {
    let mut text = String::new();
    let mut at = start;
    while at + 2 <= data.len() {
        let unit = u16::from_le_bytes([data[at], data[at + 1]]);
        if unit == 0 {
            return Some((text, at + 2));
        }
        let character = u8::try_from(unit).ok()?;
        if !(character.is_ascii_graphic() || character == b' ') {
            return None;
        }
        text.push(char::from(character));
        at += 2;
    }
    None
}

/// The scene the port drives: published frames, the queued command batch of the
/// frame being built, and the visual slots the previous frame left live.
#[derive(Debug)]
pub struct Scene {
    client: ClientId,
    pics: PicTable,
    /// Published image resources, keyed by the native site and segment that own
    /// them, so a frame is uploaded once and then re-addressed.
    uploads: BTreeMap<(u32, usize), VfsPath>,
    next_upload: u32,
    queued: Vec<Command>,
    live: BTreeSet<u32>,
    slot: u32,
}

impl Scene {
    /// A scene for one client over the recovered path table.
    pub fn new(client: ClientId, pics: PicTable) -> Self {
        Self {
            client,
            pics,
            uploads: BTreeMap::new(),
            next_upload: 0,
            queued: Vec::new(),
            live: BTreeSet::new(),
            slot: 0,
        }
    }

    /// The commands queued for the frame that is not submitted yet.
    pub fn queued(&self) -> &[Command] {
        &self.queued
    }

    /// Draw one native call into the current frame.
    pub fn draw(&mut self, host: &mut dyn HostServices, draw: &NativeDraw<'_>) -> Result<()> {
        match draw {
            NativeDraw::Frame {
                site,
                segment,
                dest,
                tint,
            } => {
                let literal = self.pics.path(*site)?;
                let asset = match self.uploads.get(&(*site, *segment)).cloned() {
                    Some(path) => path,
                    None => {
                        let path = VfsPath::new(Mount::Asset, &literal.replace('\\', "/"))
                            .with_context(|| format!("native path {literal:?} at RVA {site:#x}"))?;
                        let bytes = host.read(self.client, &path)?;
                        let atlas = crate::image::decode_tad(&bytes)
                            .with_context(|| format!("{literal} at RVA {site:#x}"))?;
                        // The native upload path rejects an index past the header
                        // count with `[SetTex2S] idx OOR`.
                        let surface = atlas.segment(*segment)?;
                        let upload = self.next_upload;
                        self.next_upload += 1;
                        let image = host.upload_rgba(
                            self.client,
                            upload,
                            surface.width,
                            surface.height,
                            &surface.rgba,
                        )?;
                        self.uploads.insert((*site, *segment), image.clone());
                        image
                    }
                };
                self.push(Visual::Sprite(Sprite {
                    asset,
                    bounds: *dest,
                    tint: *tint,
                }));
            }
            NativeDraw::Text {
                site,
                format,
                args,
                style,
            } => {
                text_site(*site)?;
                let text = format_site(format, args)
                    .with_context(|| format!("Pasture text site {site:#x}"))?;
                let library = host.font_library(self.client)?;
                let font = match library.resolve_alias(NATIVE_FACE)? {
                    Some(alias) => alias,
                    None => {
                        host.append_log(
                            self.client,
                            &format!(
                                "Pasture face {NATIVE_FACE} has no published alias; \
                                 text site {site:#x} draws with the host default face"
                            ),
                        )?;
                        FALLBACK_FACE.to_owned()
                    }
                };
                let layout = host.text_measurement(self.client)?;
                let lines = wrap_fixed_width(&*layout, &font, style, &text)
                    .with_context(|| format!("Pasture text site {site:#x}"))?;
                if lines.is_empty() {
                    return Ok(());
                }
                let step = layout
                    .measure_simple(&font, f32::from(style.size_px), &lines[0])?
                    .line_height
                    .ceil()
                    .max(1.0);
                let height = u32::try_from(step as i32).context("fixed-width line step")?;
                let height_step = i32::try_from(height).context("fixed-width line step")?;
                for (index, line) in lines.iter().enumerate() {
                    let offset = i32::try_from(index)
                        .context("fixed-width line index")?
                        .saturating_mul(height_step);
                    self.push(Visual::Text(TextRun {
                        text: line.clone(),
                        font: font.clone(),
                        size_px: style.size_px,
                        bounds: Rect {
                            x: style.bounds.x,
                            y: style.bounds.y.saturating_add(offset),
                            width: style.bounds.width,
                            height,
                        },
                        color: style.color,
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }));
                }
            }
        }
        Ok(())
    }

    /// Submit the queued frame and retire the slots it no longer draws.
    ///
    /// Removals go first so an id that disappears and reappears in the same
    /// frame is retired before it is put again.
    pub fn finish(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut batch = Vec::with_capacity(self.queued.len() + self.live.len());
        for stale in self.live.range(self.slot..) {
            batch.push(Command::RemoveVisual { id: *stale });
        }
        batch.append(&mut self.queued);
        host.submit(self.client, &batch)?;
        self.live = (0..self.slot).collect();
        self.slot = 0;
        Ok(())
    }

    /// Queue one visual in the next slot of this frame. The slot is the visual
    /// id and the draw order, so the same draw sequence yields the same batch.
    fn push(&mut self, visual: Visual) {
        let id = self.slot;
        self.slot += 1;
        self.queued.push(Command::PutVisual {
            id,
            node: VisualNode {
                z: id as i32,
                visual,
            },
        });
    }
}
