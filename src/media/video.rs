//! Only a few decoded frames are in memory at a time. The video source
//! is a verified Keybase attachment, never a URL or a path supplied by chat.
use super::image::{NO_VIDEO, VIDEO_ERROR, container, ffmpeg};
use async_process::{Command, Stdio};
use futures_lite::{
    future,
    io::{AsyncReadExt, AsyncWriteExt},
};
use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use std::{path::Path, sync::Arc, time::Duration};

pub(crate) type Decoded = Result<Arc<RenderImage>, &'static str>;
const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;
const FPS: u32 = 24;

pub(crate) fn position(frames: u64) -> Duration {
    Duration::from_secs_f64(frames as f64 / f64::from(FPS))
}

fn input(cmd: &mut Command, format: &str) {
    cmd.args([
        "-loglevel",
        "quiet",
        "-protocol_whitelist",
        "cache,pipe",
        "-read_ahead_limit",
        "-1",
        "-f",
        format,
        "-i",
        "cache:pipe:0",
    ])
    .env_remove("FFREPORT")
    .env_remove("KEYCAP_GITHUB_TOKEN")
    .env_remove("KEYCAP_LINEAR_API_KEY")
    .stdin(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
}

pub(crate) async fn stream(
    data: Arc<Vec<u8>>,
    frames: &async_channel::Sender<Decoded>,
) -> Result<(), &'static str> {
    let mut cmd = Command::from(ffmpeg());
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH").filter(|p| !p.is_empty()) {
        cmd.env("PATH", path);
    }
    cmd.args(["-nostdin", "-max_pixels", "16777216", "-threads", "1"]);
    input(&mut cmd, container(&data)?);
    let filter = format!(
        "fps={FPS},scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=decrease,\
         pad={WIDTH}:{HEIGHT}:(ow-iw)/2:(oh-ih)/2"
    );
    let mut child = cmd
        .args([
            "-an", "-sn", "-dn", "-vf", &filter, "-pix_fmt", "bgra", "-f", "rawvideo", "pipe:1",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| NO_VIDEO)?;

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let read = async move {
        let mut played = false;
        loop {
            let mut frame = RgbaImage::new(WIDTH, HEIGHT);
            let bytes: &mut [u8] = &mut frame;
            let n = stdout.read(bytes).await.map_err(|_| VIDEO_ERROR)?;
            if n == 0 {
                break;
            }
            stdout
                .read_exact(&mut bytes[n..])
                .await
                .map_err(|_| VIDEO_ERROR)?;
            // FFmpeg already supplied the BGRA layout GPUI expects.
            let picture = RenderImage::new(vec![Frame::new(frame)]);
            frames
                .send(Ok(Arc::new(picture)))
                .await
                .map_err(|_| VIDEO_ERROR)?;
            played = true;
        }
        if child.status().await.is_ok_and(|s| s.success()) && played {
            Ok(())
        } else {
            Err(VIDEO_ERROR)
        }
    };
    // Input and output must make progress together even on clips larger
    // than a pipe buffer. Dropping the playback task kills and reaps the child.
    let (_, result) = future::zip(async move { stdin.write_all(&data).await }, read).await;
    result
}

/// Start an audio-only sink on explicit unmute. Trim decoded samples instead
/// of seeking a potentially non-seekable pipe on resume.
pub(crate) async fn audio(data: Arc<Vec<u8>>, from: Duration) -> Result<(), &'static str> {
    let executable = std::env::var_os("KEYCAP_FFPLAY")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            Path::new(ffmpeg().get_program())
                .with_file_name("ffplay")
                .into_os_string()
        });
    let mut cmd = Command::new(executable);
    #[cfg(test)]
    cmd.env("SDL_AUDIODRIVER", "dummy");
    cmd.args([
        "-nodisp",
        "-autoexit",
        "-vn",
        "-sn",
        "-af",
        &format!("atrim=start={},asetpts=PTS-STARTPTS", from.as_secs_f64()),
    ]);
    input(&mut cmd, container(&data)?);
    let mut child = cmd
        .stdout(Stdio::null())
        .spawn()
        .map_err(|_| "Install ffplay for audio")?;
    let _ = child.stdin.take().unwrap().write_all(&data).await;
    if child.status().await.is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err("No audio")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_video_does_not_launch_a_player() {
        let (tx, _rx) = async_channel::bounded(2);
        let data = Arc::new(b"file:///tmp/video".to_vec());
        assert_eq!(
            future::block_on(stream(data.clone(), &tx)),
            Err(VIDEO_ERROR)
        );
        assert_eq!(
            future::block_on(audio(data, Duration::ZERO)),
            Err(VIDEO_ERROR)
        );
    }

    #[test]
    #[ignore = "requires ffmpeg and ffplay"]
    fn video_audio_uses_a_headless_sink() {
        let sample = ffmpeg()
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=660:duration=1",
                "-movflags",
                "frag_keyframe+empty_moov",
                "-c:a",
                "aac",
                "-f",
                "mp4",
                "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(sample.status.success());
        future::block_on(audio(Arc::new(sample.stdout), Duration::from_millis(500))).unwrap();
    }

    #[test]
    #[ignore = "requires ffmpeg"]
    fn full_video_plays_inline_beyond_six_seconds() {
        // A conventional MP4 puts the index after the media and must seek backwards.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.mp4");
        let sample = ffmpeg()
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=192x144:duration=7",
                "-c:v",
                "mpeg4",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(sample.status.success());
        let data = std::fs::read(path).unwrap();
        let offset = |atom| data.windows(4).position(|w| w == atom).unwrap();
        assert!(offset(b"mdat") < offset(b"moov"));
        let (tx, rx) = async_channel::bounded(2);
        let (result, frames) = future::block_on(future::zip(
            async move { stream(Arc::new(data), &tx).await },
            async move {
                let mut n = 0;
                while let Ok(frame) = rx.recv().await {
                    assert_eq!(
                        frame.unwrap().as_bytes(0).unwrap().len(),
                        (WIDTH * HEIGHT * 4) as usize
                    );
                    n += 1;
                }
                n
            },
        ));
        result.unwrap();
        assert!(position(frames) > Duration::from_secs(6));
    }
}
