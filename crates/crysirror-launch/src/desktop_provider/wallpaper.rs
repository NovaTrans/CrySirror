// SPDX-License-Identifier: MPL-2.0
//! Prepare the chosen native desktop layout on the presenting host's worker.
//! Only the generated bitmap path reaches the OS. No script supplied paths
//! or program names participate in the command.
use super::{failure, io, run};
use crysirror_core::{Error, Result, service::WallpaperPlacement};
use image::{Rgb, RgbImage, imageops};
use std::{path::Path, process::Command, sync::Arc};

fn layout(
    size: [u32; 2],
    rgba: &[u8],
    screen: [u32; 2],
    style: WallpaperPlacement,
) -> Result<RgbImage> {
    let source = RgbImage::from_raw(
        size[0],
        size[1],
        rgba.chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
    )
    .ok_or(Error::Invalid("desktop image data"))?;
    if size == screen {
        return Ok(source);
    }
    if style == WallpaperPlacement::Stretch {
        return Ok(imageops::resize(
            &source,
            screen[0],
            screen[1],
            imageops::FilterType::Triangle,
        ));
    }
    let mut canvas = RgbImage::from_pixel(screen[0], screen[1], Rgb([0; 3]));
    if style == WallpaperPlacement::Center {
        imageops::replace(
            &mut canvas,
            &source,
            (i64::from(screen[0]) - i64::from(size[0])) / 2,
            (i64::from(screen[1]) - i64::from(size[1])) / 2,
        );
    } else {
        // Copy a complete repeated scanline, including a clipped trailing tile.
        let stride = screen[0] as usize * 3;
        let src_stride = size[0] as usize * 3;
        for (y, row) in canvas.as_flat_samples_mut().samples.chunks_exact_mut(stride).enumerate() {
            let start = (y % size[1] as usize) * src_stride;
            let src = &source.as_raw()[start..start + src_stride];
            for chunk in row.chunks_mut(src_stride) {
                chunk.copy_from_slice(&src[..chunk.len()]);
            }
        }
    }
    Ok(canvas)
}

pub(super) fn apply(
    root: &Path,
    size: [u32; 2],
    rgba: Arc<[u8]>,
    screen: [u32; 2],
    style: WallpaperPlacement,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    let canvas = layout(size, &rgba, screen, style)?;
    std::fs::create_dir_all(root).map_err(io)?;
    let mut temp = tempfile::NamedTempFile::new_in(root).map_err(io)?;
    image::codecs::bmp::BmpEncoder::new(temp.as_file_mut())
        .encode(
            canvas.as_raw(),
            screen[0],
            screen[1],
            image::ColorType::Rgb8,
        )
        .map_err(|e| Error::Io(e.to_string()))?;
    check()?;
    let dest = root.join("desktop-background.bmp");
    temp.persist(&dest).map_err(|e| io(e.error))?;
    present(&dest, check)
}

#[cfg(target_os = "macos")]
fn present(path: &Path, check: &dyn Fn() -> Result<()>) -> Result<()> {
    // Use AppKit's main screen and report NSError rather than assuming success.
    let script = r#"ObjC.import('AppKit'); function run(args) {
        const w=$.NSWorkspace.sharedWorkspace, e=Ref();
        if (!w.setDesktopImageURLForScreenOptionsError($.NSURL.fileURLWithPath(args[0]), $.NSScreen.mainScreen, $({}), e))
            throw Error(ObjC.unwrap(e[0].localizedDescription));
    }"#;
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args(["-l", "JavaScript", "-e", script, "--"]).arg(path);
    let out = run(cmd, None, check)?;
    if out.status.success() {
        Ok(())
    } else {
        Err(failure(&out))
    }
}
#[cfg(target_os = "windows")]
fn present(path: &Path, check: &dyn Fn() -> Result<()>) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
    };
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    check()?;
    // SPI consumes the terminated path during this call.
    if unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            name.as_ptr().cast_mut().cast(),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    } == 0
    {
        return Err(io(std::io::Error::last_os_error()));
    }
    Ok(())
}
#[cfg(target_os = "linux")]
fn present(path: &Path, check: &dyn Fn() -> Result<()>) -> Result<()> {
    // Escape the host path as a file URI for the GNOME settings service.
    let path = path.canonicalize().map_err(io)?;
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for b in path.as_os_str().as_bytes().iter().copied() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            uri.push(char::from(b));
        } else {
            use std::fmt::Write;
            let _ = write!(uri, "%{b:02X}");
        }
    }
    let mut cmd = Command::new("gsettings");
    cmd.args(["set", "org.gnome.desktop.background", "picture-uri", &uri]);
    let out = run(cmd, None, check)?;
    if out.status.success() {
        Ok(())
    } else {
        Err(failure(&out))
    }
}
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn present(_: &Path, _: &dyn Fn() -> Result<()>) -> Result<()> {
    Err(Error::Unsupported("desktop wallpaper presenter"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_layout_centers_tiles_and_stretches_the_supplied_pixels() {
        let pixels = [240, 0, 0, 255, 0, 200, 0, 255];
        let colors = |style| layout([2, 1], &pixels, [4, 3], style).unwrap();
        assert_eq!(
            colors(WallpaperPlacement::Center).get_pixel(0, 0).0,
            [0, 0, 0]
        );
        assert_eq!(
            colors(WallpaperPlacement::Center).get_pixel(1, 1).0,
            [240, 0, 0]
        );
        assert_eq!(
            colors(WallpaperPlacement::Tile).get_pixel(3, 2).0,
            [0, 200, 0]
        );
        assert_eq!(
            colors(WallpaperPlacement::Stretch).get_pixel(3, 2).0,
            [0, 200, 0]
        );
    }
}
