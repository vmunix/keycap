use super::MAX_BYTES;
use gpui_kit::RenderImage;
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits,
    codecs::gif::GifDecoder,
};
use std::{
    io::{Cursor, Read, Write},
    process::{Command, Stdio},
    sync::Arc,
};

const INVALID: &str = "Cannot decode this preview";
const TOO_BIG: &str = "Image exceeds the size limit";
const MAX_EDGE: u32 = 8192;
const MAX_DECODED_BYTES: u64 = 96 * 1024 * 1024;
pub(super) const NO_VIDEO: &str = "Install ffmpeg or set KEYCAP_FFMPEG";
pub(super) const VIDEO_ERROR: &str = "Cannot play this video";

/// Decode in the background. RenderImage takes BGRA frames, not encoded files.
pub(super) fn decode(input: Vec<u8>, motion: bool) -> Result<Arc<RenderImage>, &'static str> {
    decode_image(&input, motion, (960, 540))
}

pub(super) fn original(data: &[u8]) -> Result<Arc<RenderImage>, &'static str> {
    // Animate GIFs in the viewer only when all frames fit at native resolution
    // without shrinking or truncation; otherwise keep a truthful full-size still.
    let is_gif = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.format())
        == Some(ImageFormat::Gif);
    if is_gif && let Some(animated) = decode_native_gif(data) {
        return Ok(animated);
    }
    decode_image(data, false, (MAX_EDGE, MAX_EDGE))
}

#[cfg(target_os = "macos")]
pub(crate) fn encode_png(data: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| INVALID)?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP)
    ) {
        return Err(INVALID);
    }
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|_| INVALID)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) * 4 > MAX_DECODED_BYTES {
        return Err(TOO_BIG);
    }
    limits.reserve(decoder.total_bytes()).map_err(|_| TOO_BIG)?;
    decoder.set_limits(limits).map_err(|_| TOO_BIG)?;
    let orientation = decoder.orientation();
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
    if let Ok(orientation) = orientation {
        decoded.apply_orientation(orientation);
    }
    let mut png = Vec::new();
    decoded
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|_| INVALID)?;
    Ok(png)
}

fn decode_native_gif(data: &[u8]) -> Option<Arc<RenderImage>> {
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    let mut decoder = GifDecoder::new(Cursor::new(data)).ok()?;
    decoder.set_limits(limits).ok()?;
    let mut frames = Vec::new();
    let mut remaining = 32 * 1024 * 1024usize;
    let mut source_pixels = 0usize;
    for frame in decoder.into_frames() {
        if frames.len() >= 240 {
            return None;
        }
        let frame = frame.ok()?;
        let bytes = frame.buffer().len();
        source_pixels += bytes / 4;
        if source_pixels > 64_000_000 || bytes > remaining {
            return None;
        }
        remaining -= bytes;
        frames.push(bgra(frame, MAX_EDGE, MAX_EDGE));
    }
    (frames.len() > 1).then(|| Arc::new(RenderImage::new(frames)))
}

pub(super) fn decode_image(
    data: &[u8],
    motion: bool,
    bounds: (u32, u32),
) -> Result<Arc<RenderImage>, &'static str> {
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| INVALID)?;
    if reader.format() == Some(ImageFormat::Gif) && motion {
        let mut decoder = GifDecoder::new(Cursor::new(data)).map_err(|_| INVALID)?;
        decoder.set_limits(limits).map_err(|_| TOO_BIG)?;
        let mut frames = Vec::new();
        let mut remaining = 32 * 1024 * 1024;
        let mut source_pixels = 0;
        for frame in decoder.into_frames().take(240) {
            let frame = frame.map_err(|_| INVALID)?;
            source_pixels += frame.buffer().len() / 4;
            if source_pixels > 64_000_000 {
                break;
            }
            let frame = bgra(frame, 480, 270);
            if frame.buffer().len() > remaining {
                break;
            }
            remaining -= frame.buffer().len();
            frames.push(frame);
        }
        if frames.is_empty() {
            return Err(INVALID);
        }
        Ok(Arc::new(RenderImage::new(frames)))
    } else {
        if !matches!(
            reader.format(),
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP)
        ) {
            return Err(INVALID);
        }
        reader.limits(limits.clone());
        let mut decoder = reader.into_decoder().map_err(|_| INVALID)?;
        let (w, h) = decoder.dimensions();
        if u64::from(w) * u64::from(h) * 4 > MAX_DECODED_BYTES {
            return Err(TOO_BIG);
        }
        // Mirror ImageReader::decode's allocation budget while retaining EXIF orientation.
        limits.reserve(decoder.total_bytes()).map_err(|_| TOO_BIG)?;
        decoder.set_limits(limits).map_err(|_| TOO_BIG)?;
        let orientation = decoder.orientation();
        let mut decoded = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
        if let Ok(orientation) = orientation {
            decoded.apply_orientation(orientation);
        }
        let rgba = decoded.into_rgba8();
        Ok(Arc::new(RenderImage::new(vec![bgra(
            Frame::new(rgba),
            bounds.0,
            bounds.1,
        )])))
    }
}

fn bgra(frame: Frame, w: u32, h: u32) -> Frame {
    let delay = frame.delay();
    let mut image = frame.into_buffer();
    if image.width() > w || image.height() > h {
        image = DynamicImage::ImageRgba8(image).thumbnail(w, h).into_rgba8();
    }
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Frame::from_parts(image, 0, 0, delay)
}

#[cfg(any(target_os = "macos", test))]
fn resolve_tool(name: &str, path: Option<&std::ffi::OsStr>, extra: &[&str]) -> std::ffi::OsString {
    use std::{os::unix::fs::PermissionsExt, path::PathBuf};
    let dirs = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| !dir.as_os_str().is_empty())
        .chain(extra.iter().map(PathBuf::from));
    dirs.map(|dir| dir.join(name))
        .find(|file| {
            file.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .map(PathBuf::into_os_string)
        .unwrap_or_else(|| std::ffi::OsString::from(name))
}

/// Locate an external CLI tool, checking standard Homebrew paths on macOS
/// because Finder-launched apps may not inherit the user's shell PATH.
pub(super) fn tool(name: &str) -> Command {
    #[cfg(target_os = "macos")]
    {
        let path = std::env::var_os("PATH");
        Command::new(resolve_tool(
            name,
            path.as_deref(),
            &["/opt/homebrew/bin", "/usr/local/bin"],
        ))
    }
    #[cfg(not(target_os = "macos"))]
    Command::new(name)
}

/// Set KEYCAP_FFMPEG to the executable path for launches without a shell PATH.
pub(super) fn ffmpeg() -> Command {
    if let Some(executable) = std::env::var_os("KEYCAP_FFMPEG").filter(|path| !path.is_empty()) {
        return Command::new(executable);
    }
    tool("ffmpeg")
}

/// Accept only direct media containers. The cache protocol lets FFmpeg seek
/// in an MP4 stream whose index is at the end. No paths or URLs come from chat.
pub(super) fn container(data: &[u8]) -> Result<&'static str, &'static str> {
    if data.get(4..8) == Some(b"ftyp") {
        Ok("mov")
    } else if data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Ok("matroska")
    } else {
        Err(VIDEO_ERROR)
    }
}

pub(super) fn video_preview(data: Vec<u8>) -> Result<super::Card, &'static str> {
    let format = container(&data)?;
    let mut cmd = ffmpeg();
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH").filter(|p| !p.is_empty()) {
        cmd.env("PATH", path);
    }
    let mut child = cmd
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-timelimit",
            "12",
            "-max_pixels",
            "16777216",
            "-threads",
            "1",
            "-protocol_whitelist",
            "cache,pipe",
            "-f",
            format,
            "-read_ahead_limit",
            "-1",
            "-i",
            "cache:pipe:0",
            "-t",
            "6",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            "fps=10,scale=384:216:force_original_aspect_ratio=decrease",
            "-f",
            "gif",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| NO_VIDEO)?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let mut bytes = Vec::new();
    let success = std::thread::scope(|scope| {
        let source = data.as_slice();
        scope.spawn(move || {
            let _ = input.write_all(source);
        });
        if output
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() > MAX_BYTES
        {
            let _ = child.kill();
        }
        child.wait().is_ok_and(|s| s.success())
    });
    if !success || bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(VIDEO_ERROR);
    }
    Ok(super::Card::Video(decode(bytes, true)?, Arc::new(data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_resolution_skips_non_executable_files_and_empty_path_entries() {
        use std::{ffi::OsStr, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let non_exec = first.join("gh");
        std::fs::write(&non_exec, b"not executable").unwrap();
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
        let real = second.join("gh");
        std::fs::write(&real, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = format!(":{}", first.display());
        assert_eq!(
            resolve_tool("gh", Some(OsStr::new(&path)), &[second.to_str().unwrap()]),
            real.as_os_str()
        );
        assert_eq!(
            resolve_tool("gh", Some(OsStr::new("")), &[]),
            OsStr::new("gh")
        );
    }

    #[test]
    fn portrait_jpeg_is_upright_in_both_views() {
        use image::{ImageEncoder, codecs::jpeg::JpegEncoder};
        let mut jpeg = vec![];
        let mut encoder = JpegEncoder::new(&mut jpeg);
        // Little-endian TIFF with one orientation entry (rotate 90 degrees).
        encoder
            .set_exif_metadata(vec![
                73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
            ])
            .unwrap();
        encoder
            .encode_image(&DynamicImage::new_rgb8(12, 6))
            .unwrap();
        for view in [decode(jpeg.clone(), false), original(&jpeg)] {
            let size = view.unwrap().size(0);
            assert_eq!((size.width.0, size.height.0), (6, 12));
        }
    }

    #[test]
    fn viewer_keeps_screenshot_pixels_while_inline_rendering_scales_down() {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(1440, 12)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let bytes = bytes.into_inner();
        let thumb = decode(bytes.clone(), false).unwrap();
        assert_eq!(thumb.size(0).width.0, 960);
        let full = original(&bytes).unwrap();
        assert_eq!(full.size(0).width.0, 1440);
        assert_eq!(full.size(0).height.0, 12);
    }

    #[test]
    fn autoplay_changes_frame_count_and_converts_red_to_bgra() {
        let mut bytes = vec![];
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for pixel in [[255, 0, 0, 255], [0, 255, 0, 255]] {
                let frame = Frame::new(image::RgbaImage::from_pixel(1, 1, image::Rgba(pixel)));
                encoder.encode_frame(frame).unwrap();
            }
        }
        let still = decode(bytes.clone(), false).unwrap();
        assert_eq!(still.frame_count(), 1);
        assert_eq!(still.as_bytes(0).unwrap(), [0, 0, 255, 255]);
        assert_eq!(decode(bytes.clone(), true).unwrap().frame_count(), 2);
        assert_eq!(original(&bytes).unwrap().frame_count(), 2);
        assert!(decode(b"not an image".to_vec(), false).is_err());
    }

    #[test]
    #[ignore = "requires ffmpeg"]
    fn short_video_plays_inline() {
        let video = ffmpeg()
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x64:duration=1",
                "-f",
                "mp4",
                "-movflags",
                "frag_keyframe+empty_moov",
                "-vcodec",
                "mpeg4",
                "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(video.status.success());
        let super::super::Card::Video(frames, original) =
            video_preview(video.stdout.clone()).unwrap()
        else {
            panic!()
        };
        assert!(frames.frame_count() > 1);
        assert_eq!(*original, video.stdout);
    }
}
