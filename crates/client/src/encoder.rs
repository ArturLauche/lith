use std::fs;
use std::io;
use std::process::Stdio;
use std::time::{Duration, Instant};

fn ffmpeg_probe(args: &[&str]) -> io::Result<bool> {
    let mut child = crate::platform::tool("ffmpeg")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| crate::platform::media_spawn_error("ffmpeg", error))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(false);
            }
            Ok(None) if start.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(false);
            }
        }
    }
}

pub fn detect(mode: &str) -> io::Result<(String, Vec<String>)> {
    let software = || {
        ffmpeg_probe(&[
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=256x256:r=1",
            "-frames:v",
            "1",
            "-c:v",
            "libx264",
            "-f",
            "null",
            "-",
        ])
    };
    if mode == "Software" {
        return software()?
            .then_some((
                "Software".into(),
                vec![
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                ],
            ))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "libx264 encoder is unavailable")
            });
    }
    let vaapi = (cfg!(unix) && mode != "NVENC")
        .then(|| fs::read_dir("/dev/dri").ok())
        .flatten()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("renderD"))
                && ffmpeg_probe(&[
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-vaapi_device",
                    &path.to_string_lossy(),
                    "-f",
                    "lavfi",
                    "-i",
                    "color=s=256x256:r=1",
                    "-frames:v",
                    "1",
                    "-vf",
                    "format=nv12,hwupload",
                    "-c:v",
                    "h264_vaapi",
                    "-f",
                    "null",
                    "-",
                ])
                .unwrap_or(false)
        });
    let nvenc = || {
        ffmpeg_probe(&[
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=256x256:r=1",
            "-frames:v",
            "1",
            "-c:v",
            "h264_nvenc",
            "-f",
            "null",
            "-",
        ])
    };
    match mode {
        "Auto" | "Hardware" | "VAAPI" if vaapi.is_some() => Ok((
            "VAAPI".into(),
            vec![
                "-vaapi_device".into(),
                vaapi.unwrap().to_string_lossy().into_owned(),
                "-vf".into(),
                "format=nv12,hwupload".into(),
                "-c:v".into(),
                "h264_vaapi".into(),
            ],
        )),
        "Auto" | "Hardware" | "NVENC" if nvenc()? => {
            Ok(("NVENC".into(), vec!["-c:v".into(), "h264_nvenc".into()]))
        }
        "Auto" if software()? => Ok((
            "Software".into(),
            vec![
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "veryfast".into(),
            ],
        )),
        _ => {
            if mode == "VAAPI" {
                ffmpeg_probe(&["-version"])?;
            }
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                if mode == "Auto" {
                    "no usable H.264 encoder found"
                } else {
                    "selected hardware encoder is unavailable"
                },
            ))
        }
    }
}

/// Graphics cards encode H.264 only up to this many pixels on each side.
pub const LARGEST: u32 = 4096;

/// Video arguments for RGB screen frames, converted to BT.709 because players read HD that way.
/// VAAPI converts on the GPU when the driver can; doing it in software costs most of a core.
/// With `fit` the picture is made small enough for graphics cards, if it is not already.
pub fn capture_video_args(
    encoder_args: &[String],
    size: Option<(u32, u32)>,
    fit: bool,
) -> Vec<String> {
    let (width, height) = size.map_or_else(
        || ("iw".to_owned(), "ih".to_owned()),
        |(width, height)| (width.to_string(), height.to_string()),
    );
    let [width, height] = [&width, &height].map(|side| {
        // Multiplied first, so that whole numbers stay exact.
        let side = if fit {
            format!("min({side}\\,{side}*{LARGEST}/max({width}\\,{height}))")
        } else {
            side.clone()
        };
        format!("max(2\\,trunc({side}/2)*2)")
    });
    let colour = "out_color_matrix=bt709:out_range=tv";
    let gpu = format!("hwupload,scale_vaapi=w={width}:h={height}:format=nv12:{colour}");
    let device = encoder_args
        .iter()
        .position(|arg| arg == "-vaapi_device")
        .and_then(|index| encoder_args.get(index + 1));
    let mut args = match device {
        Some(device) if converts_on_gpu(device, &gpu) => {
            ["-vaapi_device", device, "-vf", &gpu, "-c:v", "h264_vaapi"]
                .map(str::to_owned)
                .to_vec()
        }
        _ => configure_video_args(
            encoder_args,
            Some(&format!("scale={width}:{height}:{colour}")),
        ),
    };
    for (option, value) in [
        ("-colorspace", "bt709"),
        ("-color_primaries", "bt709"),
        ("-color_trc", "bt709"),
        ("-color_range", "tv"),
    ] {
        args.extend([option.to_owned(), value.to_owned()]);
    }
    args
}

fn converts_on_gpu(device: &str, filter: &str) -> bool {
    // Every capture format must upload, since the format is negotiated later.
    ["bgr0", "bgra", "rgb0", "rgba"].iter().all(|format| {
        ffmpeg_probe(&[
            "-hide_banner",
            "-loglevel",
            "error",
            "-vaapi_device",
            device,
            "-f",
            "lavfi",
            "-i",
            &format!("color=s=256x256:r=1,format={format}"),
            "-frames:v",
            "1",
            "-vf",
            filter,
            "-c:v",
            "h264_vaapi",
            "-f",
            "null",
            "-",
        ])
        .unwrap_or(false)
    })
}

pub fn configure_video_args(encoder_args: &[String], filter: Option<&str>) -> Vec<String> {
    let mut args = encoder_args.to_vec();
    if let Some(filter) = filter {
        if let Some(index) = args.iter().position(|arg| arg == "-vf") {
            args[index + 1] = format!("{filter},{}", args[index + 1]);
        } else {
            args.extend(["-vf".to_owned(), filter.to_owned()]);
        }
    }
    if !args.iter().any(|arg| arg == "h264_vaapi") {
        args.extend(["-pix_fmt".to_owned(), "yuv420p".to_owned()]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_screens_are_made_to_fit_graphics_cards() {
        let software = ["-c:v".to_owned(), "libx264".to_owned()];
        let encoded = |screen: &str, size, fit| {
            let mut command = crate::platform::tool("ffmpeg");
            command
                .args(["-v", "info", "-f", "lavfi", "-i"])
                .arg(format!("color=s={screen}:r=1"))
                .args(["-frames:v", "1"])
                .args(capture_video_args(&software, size, fit))
                .args(["-preset", "ultrafast", "-f", "null", "-"]);
            let output = command.output().unwrap();
            let words = String::from_utf8_lossy(&output.stderr).into_owned();
            assert!(output.status.success(), "{words}");
            let video = words.lines().rfind(|line| line.contains("Video:")).unwrap();
            video
                .split([' ', ','])
                .find(|word| {
                    word.split_once('x')
                        .is_some_and(|(w, h)| w.parse::<u32>().is_ok() && h.parse::<u32>().is_ok())
                })
                .unwrap()
                .to_owned()
        };
        for (screen, size, fit, expected) in [
            ("5120x1440", None, true, "4096x1152"),
            ("7680x4320", None, true, "4096x2304"),
            ("2160x5120", None, true, "1728x4096"),
            ("5120x1440", Some((5120, 1440)), true, "4096x1152"),
            ("3840x2160", None, true, "3840x2160"),
            ("1367x769", None, true, "1366x768"),
            ("5120x1440", Some((1920, 540)), true, "1920x540"),
            ("5120x1440", None, false, "5120x1440"),
            ("1280x720", Some((7680, 2)), true, "4096x2"),
        ] {
            assert_eq!(
                encoded(screen, size, fit),
                expected,
                "{screen} {size:?} {fit}"
            );
        }
    }
}
