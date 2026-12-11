// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Scene contracts: `.tad` frames through the shared image resource and scene
//! commands, fixed-width text through the shared layout, and the recovered
//! `pic\*.tad` literal table.
//!
//! Every PE fixture is synthetic and ASCII-only in source form. The census check
//! against the installed binary runs only when `PRISON_GAME_DIR` points at an
//! installation, and it only reads.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState,
    HostServices, LogReceipt, SIMPLE_TEXT_LAYOUT, SimpleTextPlacement, TextExtent, TextMeasurement,
};
use crysirror_core::state::{
    ClientId, Color, Command, Limits, Rect, Sprite, TextRun, Visual, VisualNode,
};
use crysirror_core::{Error, Result};
use crysirror_image::{ImageSurface, encode_png};
use crysirror_pasture::render::{self, FormatArg, NativeDraw, PicTable, Scene, TextStyle};
use crysirror_pasture::title;

const CLIENT: ClientId = ClientId(7);

// -- synthetic PE and container fixtures -----------------------------------

const IMAGE_BASE: u32 = 0x400000;
const RDATA_VA: u32 = 0x1000;
const RDATA_RAW: usize = 0x200;
const RDATA_SIZE: usize = 0x400;

/// Build a PE32 image whose `.rdata` carries `content`.
fn pe_with_rdata(content: &[u8]) -> Vec<u8> {
    assert!(content.len() <= RDATA_SIZE);
    let mut image = vec![0u8; RDATA_RAW + RDATA_SIZE];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    image[pe..pe + 4].copy_from_slice(b"PE\0\0");
    image[pe + 4..pe + 6].copy_from_slice(&0x14cu16.to_le_bytes());
    image[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes());
    image[pe + 20..pe + 22].copy_from_slice(&0xe0u16.to_le_bytes());

    let optional = pe + 24;
    image[optional..optional + 2].copy_from_slice(&0x10bu16.to_le_bytes());
    image[optional + 28..optional + 32].copy_from_slice(&IMAGE_BASE.to_le_bytes());

    let table = optional + 0xe0;
    let header = &mut image[table..table + 40];
    header[..6].copy_from_slice(b".rdata");
    header[8..12].copy_from_slice(&(RDATA_SIZE as u32).to_le_bytes());
    header[12..16].copy_from_slice(&RDATA_VA.to_le_bytes());
    header[16..20].copy_from_slice(&(RDATA_SIZE as u32).to_le_bytes());
    header[20..24].copy_from_slice(&(RDATA_RAW as u32).to_le_bytes());
    header[36..40].copy_from_slice(&0x4000_0040u32.to_le_bytes());

    image[RDATA_RAW..RDATA_RAW + content.len()].copy_from_slice(content);
    image
}

/// Append one NUL-terminated UTF-16LE ASCII run and return its RVA-derived id.
fn push_literal(content: &mut Vec<u8>, literal: &str) -> u32 {
    let rva = RDATA_VA + content.len() as u32;
    for unit in literal.encode_utf16() {
        content.extend_from_slice(&unit.to_le_bytes());
    }
    content.extend_from_slice(&[0, 0]);
    rva
}

fn surface(width: u32, height: u32, seed: u8) -> ImageSurface {
    let rgba = (0..width * height)
        .flat_map(|step| {
            let step = u8::try_from(step).unwrap();
            [
                seed.wrapping_add(step * 7),
                seed.wrapping_add(step * 13),
                seed ^ 0x5a,
                255,
            ]
        })
        .collect();
    ImageSurface {
        width,
        height,
        rgba,
    }
}

/// Assemble a `.tad` container: the decimals with ` q` markers, then the PNGs.
fn tad(seed: u8, segments: usize) -> Vec<u8> {
    let pngs: Vec<Vec<u8>> = (0..segments)
        .map(|index| encode_png(&surface(2, 2, seed + index as u8)).unwrap())
        .collect();
    let mut out = pngs.len().to_string().into_bytes();
    out.extend_from_slice(b" q");
    for png in &pngs {
        out.extend_from_slice(png.len().to_string().as_bytes());
        out.extend_from_slice(b" q");
    }
    for png in &pngs {
        out.extend_from_slice(png);
    }
    out
}

/// The two literals the synthetic table carries, and their RVAs.
const BG_ONE: &str = "pic\\bg\\1.tad";
const BG_TWO: &str = "pic\\bg\\2.tad";

/// A synthetic path table together with the RVAs of the literals it holds.
struct Fixture {
    pics: PicTable,
    first: u32,
    second: u32,
}

fn fixture() -> Fixture {
    let mut content = Vec::new();
    let first = push_literal(&mut content, BG_ONE);
    let second = push_literal(&mut content, BG_TWO);
    // A non-literal wide run must not enter the table.
    push_literal(&mut content, "not a resource path");
    Fixture {
        pics: PicTable::scan(&pe_with_rdata(&content)).expect("synthetic image must scan"),
        first,
        second,
    }
}

// -- host double ------------------------------------------------------------

/// The shared text layout over a uniform cell: advance is one `size_px` per
/// character, so a wrap boundary is arithmetic a test can state.
struct Faces {
    alias: Option<&'static str>,
}

impl FontLibrary for Faces {
    fn begin(&self, _: FontLoadSpec) -> Result<FontJob> {
        Err(Error::Unsupported("pasture host double font registration"))
    }
    fn status(&self, _: FontJob) -> Result<FontLoadState> {
        Err(Error::Unsupported("pasture host double font status"))
    }
    fn is_loaded(&self, _: &str) -> Result<bool> {
        Ok(false)
    }
    fn release_job(&self, _: FontJob) -> Result<()> {
        Ok(())
    }
    fn release_font(&self, _: FontHandle) -> Result<()> {
        Ok(())
    }
    fn resolve(&self, _: &str) -> Result<Option<FontInfo>> {
        Ok(None)
    }
    fn resolve_alias(&self, name: &str) -> Result<Option<String>> {
        Ok(self
            .alias
            .filter(|_| name == render::NATIVE_FACE)
            .map(str::to_owned))
    }
}

impl TextMeasurement for Faces {
    fn measure_simple(&self, _: &str, size: f32, text: &str) -> Result<TextExtent> {
        let cells = text.chars().count() as f32;
        Ok(TextExtent {
            advance: cells * size,
            line_height: size * 1.25,
            ascent: size * 0.8,
            descent: size * 0.2,
        })
    }
    fn position_simple(&self, _: &str, size: u16, text: &str) -> Result<Vec<SimpleTextPlacement>> {
        Ok(text
            .chars()
            .enumerate()
            .map(|(index, character)| SimpleTextPlacement {
                character,
                baseline: [index as f32 * f32::from(size), 0.],
            })
            .collect())
    }
}

/// Host double: asset reads from a map, every scene command recorded.
#[derive(Default)]
struct Host {
    files: BTreeMap<String, Vec<u8>>,
    uploads: Vec<(u32, u32, u32, Vec<u8>)>,
    batches: Vec<Vec<Command>>,
    logs: Vec<String>,
    alias: Option<&'static str>,
}

impl Host {
    fn with_assets() -> Self {
        let mut files = BTreeMap::new();
        files.insert(BG_ONE.replace('\\', "/"), tad(3, 3));
        files.insert(BG_TWO.replace('\\', "/"), tad(40, 1));
        Self {
            files,
            alias: Some("simhei"),
            ..Self::default()
        }
    }
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, path: &VfsPath) -> Result<Vec<u8>> {
        self.files
            .get(path.relative())
            .cloned()
            .ok_or(Error::NotFound)
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> Result<()> {
        Err(Error::Unsupported("pasture host double writes"))
    }
}

impl HostServices for Host {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, commands: &[Command]) -> Result<()> {
        self.batches.push(commands.to_vec());
        Ok(())
    }
    fn upload_rgba(
        &mut self,
        _: ClientId,
        id: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<VfsPath> {
        self.uploads.push((id, width, height, rgba.to_vec()));
        VfsPath::new(Mount::Cache, &format!("pasture/{id}.rgba"))
    }
    fn font_library(&mut self, _: ClientId) -> Result<Arc<dyn FontLibrary>> {
        Ok(Arc::new(Faces { alias: self.alias }))
    }
    fn text_measurement(&mut self, _: ClientId) -> Result<Arc<dyn TextMeasurement>> {
        Ok(Arc::new(Faces { alias: self.alias }))
    }
    fn append_log(&mut self, _: ClientId, message: &str) -> Result<LogReceipt> {
        self.logs.push(message.to_owned());
        Ok(LogReceipt {
            client: CLIENT,
            sequence: self.logs.len() as u64,
        })
    }
}

fn rect(width: u32, height: u32) -> Rect {
    Rect {
        x: 10,
        y: 20,
        width,
        height,
    }
}

fn sprite(asset: &str, bounds: Rect, tint: Color) -> Command {
    Command::PutVisual {
        id: 0,
        node: VisualNode {
            z: 0,
            visual: Visual::Sprite(Sprite {
                asset: VfsPath::new(Mount::Cache, asset).unwrap(),
                bounds,
                tint,
            }),
        },
    }
}

// -- the leaf's anchors -----------------------------------------------------

#[test]
fn test_scene_submits_sprites_through_shared_commands() {
    let fixture = fixture();
    let site = fixture.first;
    let mut host = Host::with_assets();
    let mut scene = Scene::new(CLIENT, fixture.pics);
    let tint = Color([128, 255, 64, 200]);
    let dest = rect(320, 180);

    scene
        .draw(
            &mut host,
            &NativeDraw::Frame {
                site,
                segment: 1,
                dest,
                tint,
            },
        )
        .expect("the literal site resolves");
    scene.finish(&mut host).expect("the frame submits");

    assert_eq!(host.batches.len(), 1, "one WM_TIMER dispatch is one batch");
    assert_eq!(host.batches[0].len(), 1);
    assert_eq!(
        host.batches[0][0],
        sprite("pasture/0.rgba", dest, tint),
        "the frame is a tinted sprite: the pixel shader's `color * Texture.Sample` \
         is the shared sprite tint, with no private shader and no canvas upload"
    );
    // The batch is what the shared scene model consumes, not only a literal this
    // test wrote down: applying it produces the same tinted sprite, and applying
    // the later removal empties the scene.
    let mut state = crysirror_core::state::SceneState::default();
    state
        .apply_batch(CLIENT, &host.batches[0], Limits::default())
        .expect("the shared scene model accepts the batch");
    let order = state.draw_order();
    assert_eq!(order.len(), 1);
    assert_eq!(order[0].1.z, 0);
    assert_eq!(
        order[0].1.visual,
        Visual::Sprite(Sprite {
            asset: VfsPath::new(Mount::Cache, "pasture/0.rgba").unwrap(),
            bounds: dest,
            tint,
        })
    );
    assert_eq!(host.uploads.len(), 1, "the segment is published once");
    let (upload, width, height, rgba) = &host.uploads[0];
    assert_eq!(*upload, 0);
    assert_eq!((*width, *height), (2, 2), "the selected segment's own size");
    let atlas = crysirror_pasture::image::decode_tad(&tad(3, 3)).unwrap();
    assert_eq!(
        rgba, &atlas.segments[1].rgba,
        "segment 1 of the container is the one published"
    );
    assert_ne!(
        rgba, &atlas.segments[0].rgba,
        "segment selection is not the first segment by default"
    );
    assert_eq!(scene.queued().len(), 0, "submission drains the queue");

    // Submitting the same frame again re-addresses the published resource and
    // leaves no residue behind.
    scene
        .draw(
            &mut host,
            &NativeDraw::Frame {
                site,
                segment: 1,
                dest,
                tint,
            },
        )
        .unwrap();
    scene.finish(&mut host).unwrap();
    assert_eq!(host.uploads.len(), 1, "a redraw does not upload again");
    assert_eq!(
        host.batches[1], host.batches[0],
        "a redraw is the same batch"
    );

    // A frame that draws nothing retires the slot it used to own.
    scene.finish(&mut host).unwrap();
    assert_eq!(host.batches[2], vec![Command::RemoveVisual { id: 0 }]);
    state
        .apply_batch(CLIENT, &host.batches[2], Limits::default())
        .expect("the shared scene model accepts the removal");
    assert!(state.visuals().is_empty(), "the retired slot is gone");
    assert_eq!(host.logs.len(), 0, "no font substitution was needed");
}

#[test]
fn test_unknown_draw_behaviour_fails_with_rva() {
    // RVA 0x4a59f is `_WinMainCRTStartup`'s callee shape, not a load site: the
    // recovered literal table does not hold it, so a draw attributed to it must
    // fail instead of drawing nothing.
    let fixture = fixture();
    let mut host = Host::with_assets();
    let mut scene = Scene::new(CLIENT, fixture.pics);
    let error = scene
        .draw(
            &mut host,
            &NativeDraw::Frame {
                site: 0x4a59f,
                segment: 0,
                dest: rect(320, 180),
                tint: Color([255; 4]),
            },
        )
        .expect_err("an unrecovered load site cannot draw");
    let text = error.to_string();
    assert!(
        text.contains("0x4a59f"),
        "the failure names the RVA: {text}"
    );
    assert!(
        text.contains("no ported path"),
        "the failure says the behaviour is unported: {text}"
    );
    assert!(host.batches.is_empty(), "a refused draw submits nothing");
    assert!(host.uploads.is_empty(), "a refused draw publishes nothing");

    // A recovered load site is not a text site either: the two site spaces are
    // not interchangeable.
    let style = TextStyle {
        bounds: rect(64, 16),
        size_px: 8,
        color: Color([255; 4]),
    };
    let error = scene
        .draw(
            &mut host,
            &NativeDraw::Text {
                site: fixture.first,
                format: "%d",
                args: &[FormatArg::Int(1)],
                style: &style,
            },
        )
        .expect_err("a load site is not a text-draw site");
    assert!(error.to_string().contains("no ported path"), "{error}");

    // Every recorded text site resolves, and the dispatch set is what the
    // module says it is.
    assert_eq!(render::TEXT_SITES.len(), 4);
    for site in render::TEXT_SITES {
        assert_eq!(render::text_site(site.rva).unwrap().name, site.name);
    }
    assert!(render::text_site(0x4a59f).is_err());
}

#[test]
fn test_scene_frame_is_deterministic() {
    let fixture = fixture();
    let (first, second) = (fixture.first, fixture.second);
    let script = |scene: &mut Scene, host: &mut Host| {
        scene
            .draw(
                host,
                &NativeDraw::Frame {
                    site: first,
                    segment: 2,
                    dest: rect(1280, 720),
                    tint: Color([255; 4]),
                },
            )
            .unwrap();
        scene
            .draw(
                host,
                &NativeDraw::Frame {
                    site: second,
                    segment: 0,
                    dest: rect(64, 64),
                    tint: Color([64, 32, 16, 255]),
                },
            )
            .unwrap();
        scene.finish(host).unwrap();
        scene
            .draw(
                host,
                &NativeDraw::Frame {
                    site: first,
                    segment: 0,
                    dest: rect(1280, 720),
                    tint: Color([255; 4]),
                },
            )
            .unwrap();
        scene.finish(host).unwrap();
    };

    let mut first_scene = Scene::new(CLIENT, fixture.pics.clone());
    let mut first_host = Host::with_assets();
    script(&mut first_scene, &mut first_host);

    let mut second_scene = Scene::new(CLIENT, fixture.pics.clone());
    let mut second_host = Host::with_assets();
    script(&mut second_scene, &mut second_host);

    assert_eq!(
        first_host.batches, second_host.batches,
        "same script, same batches"
    );
    assert_eq!(
        first_host.uploads, second_host.uploads,
        "same script, same uploads"
    );
    assert_eq!(first_host.batches.len(), 2);
    assert_eq!(
        first_host.batches[0].len(),
        2,
        "draw order fixes the visual ids and z"
    );
    assert_eq!(
        first_host.batches[0][0],
        Command::PutVisual {
            id: 0,
            node: VisualNode {
                z: 0,
                visual: Visual::Sprite(Sprite {
                    asset: VfsPath::new(Mount::Cache, "pasture/0.rgba").unwrap(),
                    bounds: rect(1280, 720),
                    tint: Color([255; 4]),
                }),
            },
        }
    );
    match &first_host.batches[0][1] {
        Command::PutVisual { id, node } => {
            assert_eq!(*id, 1);
            assert_eq!(node.z, 1);
        }
        other => panic!("expected a second put, got {other:?}"),
    }
    // The second frame draws one visual, so slot 1 is retired first.
    assert_eq!(
        first_host.batches[1],
        vec![
            Command::RemoveVisual { id: 1 },
            Command::PutVisual {
                id: 0,
                node: VisualNode {
                    z: 0,
                    visual: Visual::Sprite(Sprite {
                        asset: VfsPath::new(Mount::Cache, "pasture/2.rgba").unwrap(),
                        bounds: rect(1280, 720),
                        tint: Color([255; 4]),
                    }),
                },
            },
        ],
        "removals are emitted before puts"
    );

    // A second run of the script on a live scene repeats the same frames.
    let mut repeat_scene = Scene::new(CLIENT, fixture.pics.clone());
    let mut repeat_host = Host::with_assets();
    script(&mut repeat_scene, &mut repeat_host);
    script(&mut repeat_scene, &mut repeat_host);
    assert_eq!(
        repeat_host.batches[2], repeat_host.batches[0],
        "replaying the script on a live scene is the same frame"
    );
    assert_eq!(
        repeat_host.uploads.len(),
        3,
        "each (site, segment) is published once, whatever the frame order"
    );
}

#[test]
fn test_text_draw_formats_and_wraps_through_shared_layout() {
    assert_eq!(
        render::format_site("DAY   %d", &[FormatArg::Int(3)]).unwrap(),
        "DAY   3"
    );
    assert_eq!(
        render::format_site(
            "Pt  x%d    ->   %d",
            &[FormatArg::Int(12), FormatArg::Int(7)]
        )
        .unwrap(),
        "Pt  x12    ->   7"
    );
    assert_eq!(
        render::format_site(" %d%%", &[FormatArg::Int(42)]).unwrap(),
        " 42%"
    );
    assert_eq!(
        render::format_site("DATA  %d  -AUTOSAVE-", &[FormatArg::Int(1)]).unwrap(),
        "DATA  1  -AUTOSAVE-"
    );
    assert_eq!(
        render::format_site("%s%d%%", &[FormatArg::Text("a"), FormatArg::Int(2)]).unwrap(),
        "a2%"
    );
    assert!(render::format_site("%u", &[FormatArg::Int(1)]).is_err());
    assert!(render::format_site("%d", &[]).is_err());
    assert!(render::format_site("%d", &[FormatArg::Text("x")]).is_err());
    assert!(render::format_site("100%", &[]).is_err());

    let style = TextStyle {
        bounds: Rect {
            x: 0,
            y: 8,
            width: 32,
            height: 64,
        },
        size_px: 8,
        color: Color([200, 210, 220, 255]),
    };
    let mut host = Host::with_assets();
    let mut scene = Scene::new(CLIENT, fixture().pics);
    scene
        .draw(
            &mut host,
            &NativeDraw::Text {
                site: 0x24e33,
                format: "DAY   %d",
                args: &[FormatArg::Int(3)],
                style: &style,
            },
        )
        .unwrap();
    scene.finish(&mut host).unwrap();

    assert_eq!(
        host.batches[0].len(),
        2,
        "\"DAY   3\" is 7 cells of 8 px in a 32 px box: two lines"
    );
    let lines: Vec<TextRun> = host.batches[0]
        .iter()
        .map(|command| match command {
            Command::PutVisual {
                node:
                    VisualNode {
                        visual: Visual::Text(run),
                        ..
                    },
                ..
            } => run.clone(),
            other => panic!("expected a text put, got {other:?}"),
        })
        .collect();
    assert_eq!(lines[0].text, "DAY ");
    assert_eq!(lines[1].text, "  3");
    assert_eq!(lines[0].font, "simhei", "the library alias is used");
    assert_eq!(
        lines[0].layout_profile, SIMPLE_TEXT_LAYOUT,
        "the host shapes with the layout the wrap measured with"
    );
    assert_eq!(lines[0].size_px, 8);
    assert_eq!(lines[0].color, style.color);
    assert_eq!((lines[0].bounds.x, lines[0].bounds.y), (0, 8));
    assert_eq!(
        lines[1].bounds.y, 18,
        "the second line steps by the shared line height (8 px * 1.25 -> 10)"
    );
    assert_eq!(lines[0].bounds.height, 10);
    assert!(host.logs.is_empty(), "the native face resolved");

    // Without a published `SimHei` the port draws with the host default face and
    // says so, instead of inventing metrics.
    let mut host = Host::with_assets();
    host.alias = None;
    let mut scene = Scene::new(CLIENT, fixture().pics);
    scene
        .draw(
            &mut host,
            &NativeDraw::Text {
                site: 0x1f910,
                format: "Pt  x%d    ->   %d",
                args: &[FormatArg::Int(12), FormatArg::Int(7)],
                style: &style,
            },
        )
        .unwrap();
    scene.finish(&mut host).unwrap();
    assert_eq!(host.logs.len(), 1);
    assert!(host.logs[0].contains("SimHei"), "{}", host.logs[0]);
    match &host.batches[0][0] {
        Command::PutVisual {
            node:
                VisualNode {
                    visual: Visual::Text(run),
                    ..
                },
            ..
        } => assert_eq!(run.font, render::FALLBACK_FACE),
        other => panic!("expected a text put, got {other:?}"),
    }
}

/// The reference census: 209 literals in two `.rdata` ranges against 210
/// installed `.tad` files, of which only `pic\hframe\34.tad` has no literal.
#[test]
fn test_pic_table_matches_documented_census() {
    let Some(root) = std::env::var_os("PRISON_GAME_DIR") else {
        eprintln!("test_pic_table_matches_documented_census: no PRISON_GAME_DIR; not run");
        return;
    };
    let root = PathBuf::from(root);
    let exe = fs::read(root.join("game.exe")).expect("game.exe reads");
    let table = PicTable::scan(&exe).expect("the reference build scans");

    assert_eq!(table.entries().len(), 209, "§4.2 literal census");
    let rvas: Vec<u32> = table.entries().iter().map(|entry| entry.rva).collect();
    assert_eq!(*rvas.first().unwrap(), 0x5096c);
    assert_eq!(*rvas.last().unwrap(), 0x766c0);
    assert!(
        rvas.iter()
            .all(|rva| (0x5096c..=0x523f0).contains(rva) || (0x76348..=0x766c0).contains(rva))
    );
    assert_eq!(
        table.path(0x5096c).unwrap(),
        "pic\\bg\\1.tad",
        "the first literal is the screen the tick draws first"
    );

    let mut installed = Vec::new();
    collect_tad(&root.join("pic"), &root, &mut installed);
    installed.sort();
    assert_eq!(installed.len(), 210, "§4.2 installed file count");
    let literals: Vec<String> = table
        .entries()
        .iter()
        .map(|entry| entry.path.to_ascii_lowercase())
        .collect();
    let missing: Vec<String> = installed
        .iter()
        .filter(|path| !literals.contains(&path.to_ascii_lowercase()))
        .cloned()
        .collect();
    assert_eq!(
        missing,
        vec!["pic\\hframe\\34.tad"],
        "exactly one installed container has no literal"
    );
}

/// The DATA screen's four containers and the deepest segment index its draw
/// body `0x424270` selects, read off the installed build: the literals the
/// native loader pushes are `0x44518e` (`map.tad`), `0x4451d9` (`ward.tad`),
/// `0x4451f7` (`sys.tad`) and `0x4519d` (`item.tad`).
#[test]
fn test_data_art_sites_resolve_on_the_reference_build() {
    let dir = std::env::var_os("PC2A_PASTURE_GAME")
        .or_else(|| std::env::var_os("PRISON_GAME_DIR"));
    let Some(dir) = dir else {
        eprintln!(
            "test_data_art_sites_resolve_on_the_reference_build: neither PC2A_PASTURE_GAME \
             nor PRISON_GAME_DIR is set; not run"
        );
        return;
    };
    let root = PathBuf::from(dir);
    let exe = fs::read(root.join("game.exe")).expect("game.exe reads");
    let table = PicTable::scan(&exe).expect("the reference build scans");

    let expected = [
        (title::DATA_SITE, r"pic\menu\sys.tad", title::ARROW_DOWN_SEGMENT),
        (title::WARD_SITE, r"pic\menu\ward.tad", title::ROW_ICON_ALT_SEGMENT),
        (0x76398, r"pic\menu\map.tad", title::WINDOW_ICON_SEGMENT),
        (0x763bc, r"pic\menu\item.tad", title::CLOSE_SEGMENT),
    ];
    for (rva, path, deepest) in expected {
        assert_eq!(table.path(rva).unwrap(), path, "literal at {rva:#x}");
        let bytes = fs::read(root.join(path.replace('\\', "/"))).expect("the container reads");
        let atlas = crysirror_pasture::image::decode_tad(&bytes).expect("the container decodes");
        assert!(
            atlas.segment(deepest).is_ok(),
            "{path} carries segment {deepest}, the deepest the DATA body selects"
        );
    }
}

fn collect_tad(dir: &Path, root: &Path, out: &mut Vec<String>) {    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_tad(&path, root, out);
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("tad"))
        {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            out.push(relative.to_string_lossy().replace('/', "\\"));
        }
    }
}
