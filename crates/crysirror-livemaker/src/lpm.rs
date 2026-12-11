// SPDX-License-Identifier: MPL-2.0
//! Preview menu files (`*.lpm`, `TLivePrevMenu`). Version 200 files are
//! Shift_JIS XML (`<PrevMenu><Version>200</Version>…<Button><Item>…`), as
//! shipped by 102 Processing and 死月妖花; element names are the file's own.
//! The binary layout and field identities follow the paired binary/XML readers
//! at 0x11265c and 0x111eb0 in the 1.02 executable.
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MenuButton {
    pub name: String,
    pub left: i32,
    pub top: i32,
    pub path: String,
    pub hover: String,
    pub disabled: String,
    pub disabled_hover: String,
    pub down: String,
    pub down_hover: String,
    pub group: i32,
    #[serde(default)]
    pub mask: bool,
    #[serde(default)]
    pub preview_position: [i32; 2],
    #[serde(default)]
    pub variants: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PrevMenu {
    pub background: String,
    pub size: [i32; 2],
    pub buttons: Vec<MenuButton>,
}

impl MenuButton {
    pub fn image(&self, enabled: bool, selected: bool, hover: bool) -> &str {
        let base = if !enabled {
            &self.disabled
        } else if selected {
            &self.down
        } else {
            &self.path
        };
        let over = if !enabled {
            &self.disabled_hover
        } else if selected {
            &self.down_hover
        } else {
            &self.hover
        };
        if hover && !over.is_empty() {
            over
        } else if !base.is_empty() {
            base
        } else {
            &self.path
        }
    }
}

pub fn read(bytes: &[u8], dir: &str) -> Result<PrevMenu> {
    if let Some(body) = bytes.strip_prefix(b"LivePrevMenu") {
        return binary(body, dir);
    }
    parse(&crate::lsb::cp932(bytes)?, dir)
}

fn binary(body: &[u8], dir: &str) -> Result<PrevMenu> {
    let mut r = crate::lsb::Reader::new(body);
    let version = std::str::from_utf8(r.take(3)?)?.parse::<u16>()?;
    ensure!(
        (100..=106).contains(&version),
        "unsupported binary preview menu {version}"
    );
    let size = [r.i32()?, r.i32()?];
    let count = r.count(1024)?;
    let mut buttons = Vec::with_capacity(count);
    for _ in 0..count {
        let left = r.i32()?;
        let top = r.i32()?;
        let path = crate::lcm::join(dir, &r.string()?);
        let mask = r.u8()? != 0;
        let name = r.string()?;
        let mut b = MenuButton {
            left,
            top,
            path,
            mask,
            name,
            ..Default::default()
        };
        b.hover = crate::lcm::join(dir, &r.string()?);
        let read_path = |r: &mut crate::lsb::Reader<'_>| -> Result<String> {
            Ok(crate::lcm::join(dir, &r.string()?))
        };
        let variant = |r: &mut crate::lsb::Reader<'_>, b: &mut MenuButton, k: &str| -> Result<()> {
            let value = read_path(r)?;
            if !value.is_empty() {
                b.variants.insert(k.into(), value);
            }
            Ok(())
        };
        variant(&mut r, &mut b, "OutImagePath")?;
        variant(&mut r, &mut b, "SettleImagePath")?;
        if version >= 101 {
            b.disabled = read_path(&mut r)?;
        }
        if version >= 103 {
            b.disabled_hover = read_path(&mut r)?;
            variant(&mut r, &mut b, "DisOutImagePath")?;
        }
        for key in ["InPrevPath", "OutPrevPath", "SettlePrevPath"] {
            variant(&mut r, &mut b, key)?;
        }
        if version >= 102 {
            for key in ["DisInPrevPath", "DisOutPrevPath"] {
                variant(&mut r, &mut b, key)?;
            }
        }
        b.preview_position = [r.i32()?, r.i32()?];
        variant(&mut r, &mut b, "CursorPath")?;
        if version >= 104 {
            b.down = read_path(&mut r)?;
            b.down_hover = read_path(&mut r)?;
            for key in ["DownOutImagePath", "DownInPrevPath", "DownOutPrevPath"] {
                variant(&mut r, &mut b, key)?;
            }
            b.group = r.i32()?;
        }
        if version >= 105 {
            variant(&mut r, &mut b, "DownOnPrevPath")?;
        }
        if version >= 106 {
            variant(&mut r, &mut b, "DownOffPrevPath")?;
        }
        buttons.push(b);
    }
    ensure!(r.at == body.len(), "trailing bytes in binary preview menu");
    Ok(PrevMenu {
        background: String::new(),
        size,
        buttons,
    })
}

pub fn parse(text: &str, dir: &str) -> Result<PrevMenu> {
    use xml::reader::{ParserConfig, XmlEvent};
    let mut menu = PrevMenu {
        size: [640, 480],
        ..Default::default()
    };
    let mut stack = Vec::new();
    let mut value = String::new();
    let mut item = MenuButton::default();
    let mut version = None;
    let parser = ParserConfig::new()
        .override_encoding(Some(xml::Encoding::Utf8))
        .ignore_invalid_encoding_declarations(true)
        .create_reader(text.as_bytes());
    for event in parser {
        match event? {
            XmlEvent::StartElement { name, .. } => {
                ensure!(stack.len() < 32, "preview menu XML nesting limit");
                if stack.is_empty() {
                    ensure!(name.local_name == "PrevMenu", "expected PrevMenu root");
                }
                stack.push(name.local_name);
                value.clear();
            }
            XmlEvent::Characters(s) | XmlEvent::CData(s) => value.push_str(&s),
            XmlEvent::EndElement { .. } => {
                let key = stack.pop().context("missing menu element")?;
                let v = value.trim();
                let number =
                    || -> Result<i32> { Ok(v.parse().with_context(|| format!("menu {key}"))?) };
                if stack.len() == 1 {
                    match key.as_str() {
                        "Version" => version = Some(number()?),
                        "Width" => menu.size[0] = number()?,
                        "Height" => menu.size[1] = number()?,
                        "BGFile" => menu.background = crate::lcm::join(dir, v),
                        _ => {}
                    }
                } else if stack.len() == 3 && stack[1] == "Button" && stack[2] == "Item" {
                    let path = || crate::lcm::join(dir, v);
                    match key.as_str() {
                        "Name" => item.name = v.to_owned(),
                        "Left" => item.left = number()?,
                        "Top" => item.top = number()?,
                        "Group" => item.group = number()?,
                        "Path" => item.path = path(),
                        "InImagePath" => item.hover = path(),
                        "DisImagePath" => item.disabled = path(),
                        "DisInImagePath" => item.disabled_hover = path(),
                        "DownImagePath" => item.down = path(),
                        "DownInImagePath" => item.down_hover = path(),
                        "PrevLeft" => item.preview_position[0] = number()?,
                        "PrevTop" => item.preview_position[1] = number()?,
                        "CapMask" => item.mask = v == "1" || v.eq_ignore_ascii_case("true"),
                        _ if key.ends_with("Path") && !v.is_empty() => {
                            item.variants.insert(key, path());
                        }
                        _ => {}
                    }
                } else if stack.len() == 2 && stack[1] == "Button" && key == "Item" {
                    ensure!(menu.buttons.len() < 1024, "preview menu button limit");
                    menu.buttons.push(std::mem::take(&mut item));
                }
                value.clear();
            }
            _ => {}
        }
    }
    ensure!(
        version == Some(200),
        "unsupported XML preview menu version {version:?}"
    );
    Ok(menu)
}

#[cfg(test)]
mod tests {
    #[test]
    fn binary_menu_versions_keep_coordinates_and_state_sheets_aligned() {
        fn string(b: &mut Vec<u8>, value: &str) {
            let (data, _, _) = encoding_rs::SHIFT_JIS.encode(value);
            b.extend_from_slice(&(data.len() as u32).to_le_bytes());
            b.extend_from_slice(&data);
        }
        for v in 100..=106 {
            let mut b = format!("LivePrevMenu{v}").into_bytes();
            for i in [640i32, 480, 1, -12, 30] {
                b.extend_from_slice(&i.to_le_bytes());
            }
            string(&mut b, "../base.gal");
            b.push(1);
            string(&mut b, "選択");
            for field in ["hover", "out", "settle"] {
                string(&mut b, field);
            }
            if v >= 101 {
                string(&mut b, "disabled");
            }
            if v >= 103 {
                string(&mut b, "disabled-hover");
                string(&mut b, "disabled-out");
            }
            for field in ["in-prev", "out-prev", "settle-prev"] {
                string(&mut b, field);
            }
            if v >= 102 {
                string(&mut b, "dis-in-prev");
                string(&mut b, "dis-out-prev");
            }
            for i in [55i32, 36] {
                b.extend_from_slice(&i.to_le_bytes());
            }
            string(&mut b, "cursor");
            if v >= 104 {
                for field in [
                    "down",
                    "down-hover",
                    "down-out",
                    "down-in-prev",
                    "down-out-prev",
                ] {
                    string(&mut b, field);
                }
                b.extend_from_slice(&7i32.to_le_bytes());
            }
            if v >= 105 {
                string(&mut b, "down-on");
            }
            if v >= 106 {
                string(&mut b, "down-off");
            }
            let m = super::read(&b, "ui/menu").unwrap();
            let button = &m.buttons[0];
            assert_eq!(m.size, [640, 480]);
            assert_eq!(
                (button.left, button.top, button.name.as_str()),
                (-12, 30, "選択")
            );
            assert_eq!(button.path, r"ui\base.gal");
            assert!(button.mask);
            assert_eq!(button.preview_position, [55, 36]);
            if v >= 104 {
                assert_eq!(button.group, 7);
                assert_eq!(button.image(true, true, true), r"ui\menu\down-hover");
            }
            if v >= 106 {
                assert_eq!(button.variants["DownOffPrevPath"], r"ui\menu\down-off");
            }
            assert!(super::read(&b[..b.len() - 1], "").is_err());
        }
    }

    #[test]
    fn xml_decodes_entities_and_rejects_incomplete_items() {
        let s = r#"<?xml version="1.0" encoding="Shift_JIS"?><PrevMenu><Version>200</Version><Button><Item><Name>A&amp;B</Name></Item></Button></PrevMenu>"#;
        let m = super::read(s.as_bytes(), "").unwrap();
        assert_eq!(m.size, [640, 480]);
        assert_eq!(m.buttons[0].name, "A&B");
        assert!(super::read(s.replace("</Item>", "").as_bytes(), "").is_err());
    }

    #[test]
    fn parses_version_200_buttons() {
        let xml = "<?xml version=\"1.0\" ?>\r\n<PrevMenu>\r\n<Version>200</Version><BGFile>bg.gal</BGFile><Width>1280</Width><Height>720</Height>\
<Button><Item><Left>425</Left><Top>462</Top><Path>a.gal</Path><Name>はじめから</Name><Group>0</Group><InImagePath>aon.gal</InImagePath></Item>\
<Item><Left>761</Left><Top>461</Top><Path>b.gal</Path><Name>終了</Name><Group>0</Group></Item></Button></PrevMenu>";
        let m = super::parse(xml, "グラフィック\\タイトル\\").unwrap();
        assert_eq!(m.buttons.len(), 2);
        assert_eq!(m.buttons[0].name, "はじめから");
        assert_eq!(m.buttons[0].hover, "グラフィック\\タイトル\\aon.gal");
        assert_eq!((m.buttons[1].left, m.buttons[1].top), (761, 461));
    }
}
