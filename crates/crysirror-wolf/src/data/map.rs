// SPDX-License-Identifier: MPL-2.0
//! Maps (`Data/MapData/*.mps`): a 20-byte magic (`WOLFM` with the UTF-8
//! flag at byte 16), a version int (0x64–0x66; 0x67 from 3.5 packs the
//! rest with LZ4 and adds a layer count), the tileset, size, the tile
//! layers (u32 per cell, layer-major, column-major within a layer) and the
//! events.
use super::command::{Command, Route, read_commands, read_route_commands};
use super::{Encoding, Reader, unpack_lz4};
use anyhow::{Result, bail, ensure};

const MAGIC: [u8; 20] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x57, 0x4f, 0x4c, 0x46, 0x4d, 0, 0, 0, 0, 0];

#[derive(Clone, Debug, Default)]
pub struct Page {
    /// The page's character graphic: file, direction, frame, opacity, blend.
    pub graphic: String,
    pub direction: u8,
    pub frame: u8,
    pub opacity: u8,
    pub render_mode: u8,
    pub icon: u32,
    /// Conditions (raw 1 + 4 + 16 + 16 bytes until mapped).
    pub conditions: Vec<u8>,
    /// Movement type, speed, frequency, animation speed.
    pub movement: [u8; 4],
    pub flags: u8,
    pub route: Route,
    pub commands: Vec<Command>,
    /// Trigger kind and range extension.
    pub features: u32,
    pub shadow: u8,
    pub collision: [u8; 2],
    pub page_transfer: Option<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Event {
    pub id: u32,
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub pages: Vec<Page>,
}

#[derive(Clone, Debug, Default)]
pub struct Map {
    pub version: u32,
    pub encoding: Encoding,
    pub header_byte: u8,
    pub memo: String,
    pub tileset: u32,
    pub width: u32,
    pub height: u32,
    pub layer_count: u32,
    /// 3.5 header int after the event count.
    pub extra: u32,
    /// `layer_count × width × height` tiles, layer-major, x-major.
    pub tiles: Vec<u32>,
    pub events: Vec<Event>,
}

impl Map {
    /// Layer 0 is the bottom layer. The file stores the layers top first:
    /// in every sample map only the last stored layer has no empty (0)
    /// cells and holds the ground fill, while the first holds roads and
    /// buildings (inference from the corpus, all four versions).
    pub fn tile(&self, layer: u32, x: u32, y: u32) -> u32 {
        if x >= self.width || y >= self.height || layer >= self.layer_count {
            return 0;
        }
        let stored = self.layer_count - 1 - layer;
        self.tiles[((stored * self.width + x) * self.height + y) as usize]
    }

    /// Writes a tile (layer 0 = bottom); out-of-range writes are ignored.
    pub fn set_tile(&mut self, layer: u32, x: u32, y: u32, v: u32) {
        if x >= self.width || y >= self.height || layer >= self.layer_count {
            return;
        }
        let stored = self.layer_count - 1 - layer;
        self.tiles[((stored * self.width + x) * self.height + y) as usize] = v;
    }

    pub fn parse(b: &[u8]) -> Result<Self> {
        ensure!(b.len() > 25, "map file too short");
        let utf8 = b[16] == 0x55;
        let mut magic = MAGIC;
        if utf8 {
            magic[16] = 0x55;
        }
        ensure!(b[..20] == magic, "map magic {:02x?}", &b[..20]);
        let encoding = if utf8 { Encoding::Utf8 } else { Encoding::ShiftJis };
        let mut r = Reader::new(b, encoding);
        r.seek(20)?;
        let version = r.u32()?;
        let header_byte = r.u8()?;
        let unpacked;
        let mut r = if version >= 0x67 {
            unpacked = unpack_lz4(&mut r)?;
            ensure!(r.eof(), "data after the packed map");
            Reader::new(&unpacked, encoding)
        } else {
            r
        };
        let v35 = version >= 0x67;
        let memo = r.string()?;
        let tileset = r.u32()?;
        let width = r.u32()?;
        let height = r.u32()?;
        ensure!(width <= 4096 && height <= 4096, "map size {width}×{height}");
        let event_count = r.count()?;
        let (extra, layer_count) = if v35 { (r.u32()?, r.u32()?) } else { (0, 3) };
        ensure!((1..=16).contains(&layer_count), "map layer count {layer_count}");
        let mut map = Map { version, encoding, header_byte, memo, tileset, width, height, layer_count, extra, ..Default::default() };
        let cells = (width * height * layer_count) as usize;
        // UTF-8 maps may omit the tiles (-1).
        let omitted = utf8 && r.remaining() >= 4 && {
            let at = r.at();
            let v = r.i32()?;
            r.seek(at)?;
            v == -1
        };
        if omitted {
            r.u32()?;
            map.tiles = vec![0; cells];
        } else if r.remaining() > 1 {
            map.tiles = r.bytes(cells * 4)?.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        } else {
            map.tiles = vec![0; cells];
        }
        loop {
            match r.u8()? {
                0x6f => map.events.push(read_event(&mut r, v35)?),
                0x66 => break,
                b => bail!("map event marker {b:#04x}"),
            }
        }
        ensure!(map.events.len() == event_count as usize, "map has {} events, header {event_count}", map.events.len());
        ensure!(r.eof(), "{} bytes after the map", r.remaining());
        Ok(map)
    }
}

fn read_event(r: &mut Reader, v35: bool) -> Result<Event> {
    r.expect(&[0x39, 0x30, 0, 0], "event magic")?;
    let id = r.u32()?;
    let name = r.string()?;
    let x = r.u32()?;
    let y = r.u32()?;
    let page_count = r.count()?;
    r.expect(&[0, 0, 0, 0], "event header")?;
    let mut pages = Vec::new();
    loop {
        match r.u8()? {
            0x79 => pages.push(read_page(r, v35)?),
            0x70 => break,
            b => bail!("event {id} page marker {b:#04x}"),
        }
    }
    ensure!(pages.len() == page_count as usize, "event {id} has {} pages, header {page_count}", pages.len());
    Ok(Event { id, name, x, y, pages })
}

fn read_page(r: &mut Reader, v35: bool) -> Result<Page> {
    let icon = r.u32()?;
    let graphic = r.string()?;
    let direction = r.u8()?;
    let frame = r.u8()?;
    let opacity = r.u8()?;
    let render_mode = r.u8()?;
    let conditions = r.bytes(1 + 4 + 16 + 16)?.to_vec();
    let movement: [u8; 4] = r.bytes(4)?.try_into().unwrap();
    let flags = r.u8()?;
    let route_flags = r.u8()?;
    let route = Route { flags: route_flags, commands: read_route_commands(r)? };
    let commands = read_commands(r, v35)?;
    let features = r.u32()?;
    let shadow = r.u8()?;
    let collision = [r.u8()?, r.u8()?];
    let page_transfer = if features > 3 { Some(r.u8()?) } else { None };
    r.expect_u8(0x7a, "page terminator")?;
    Ok(Page { graphic, direction, frame, opacity, render_mode, icon, conditions, movement, flags, route, commands, features, shadow, collision, page_transfer })
}
