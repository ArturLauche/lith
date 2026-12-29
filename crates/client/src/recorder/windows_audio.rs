use super::audio_timeline::{
    DEVICE_JITTER, DeviceClock, MicrophoneMute, Packet, SampleClock, SoundHealth, Timeline,
    TimelineEnd,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::{
    Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_OUTBOUND,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS,
};

pub const DEFAULT: &str = "@DEFAULT_MONITOR@";
pub const DEFAULT_MICROPHONE: &str = "@DEFAULT_SOURCE@";
const QUEUE: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    label: String,
}

impl std::fmt::Display for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

fn label(device: &cpal::Device) -> String {
    device
        .description()
        .map_or_else(|_| "Playback device".into(), |d| d.name().into())
}

pub fn devices() -> Result<Vec<Device>, String> {
    let host = cpal::default_host();
    let mut list = vec![Device {
        id: DEFAULT.into(),
        label: "Default playback device".into(),
    }];
    for device in host.output_devices().map_err(|e| e.to_string())? {
        if let Ok(id) = device.id() {
            list.push(Device {
                id: id.to_string(),
                label: label(&device),
            });
        }
    }
    Ok(list)
}

pub fn microphone_devices() -> Result<Vec<Device>, String> {
    let host = cpal::default_host();
    let mut list = vec![Device {
        id: DEFAULT_MICROPHONE.into(),
        label: "Default microphone".into(),
    }];
    for device in host.input_devices().map_err(|e| e.to_string())? {
        if let Ok(id) = device.id() {
            list.push(Device {
                id: id.to_string(),
                label: device
                    .description()
                    .map_or_else(|_| "Microphone".into(), |d| d.name().into()),
            });
        }
    }
    Ok(list)
}

pub(super) struct AudioInput {
    pub name: String,
    pub path: String,
    pub format: &'static str,
    pub rate: u32,
    pub channels: u16,
    _stream: cpal::Stream,
    start: Option<SyncSender<Instant>>,
    end: Arc<TimelineEnd>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    errors: Receiver<String>,
    mute: Option<Arc<MicrophoneMute>>,
}

impl AudioInput {
    pub fn open(
        source: &str,
        microphone: bool,
        mute: Option<Arc<MicrophoneMute>>,
        health: Arc<SoundHealth>,
    ) -> io::Result<Self> {
        let host = cpal::default_host();
        let default_source = if microphone {
            DEFAULT_MICROPHONE
        } else {
            DEFAULT
        };
        let follow_default = source == default_source;
        let device = if follow_default {
            if microphone {
                host.default_input_device()
            } else {
                host.default_output_device()
            }
        } else {
            let devices = if microphone {
                host.input_devices()
                    .map_err(io::Error::other)?
                    .collect::<Vec<_>>()
            } else {
                host.output_devices()
                    .map_err(io::Error::other)?
                    .collect::<Vec<_>>()
            };
            devices
                .into_iter()
                .find(|d| d.id().is_ok_and(|id| id.to_string() == source))
        }
        .ok_or_else(|| {
            io::Error::other(if microphone {
                "Windows microphone is unavailable"
            } else {
                "Windows playback device is unavailable"
            })
        })?;
        let id = device.id().map_err(io::Error::other)?;
        let name = label(&device);
        let native = if microphone {
            device.default_input_config().map_err(io::Error::other)?
        } else {
            device.default_output_config().map_err(io::Error::other)?
        };
        let config = native.config();
        let format = match native.sample_format() {
            cpal::SampleFormat::F32 => "f32le",
            cpal::SampleFormat::I16 => "s16le",
            cpal::SampleFormat::I24 | cpal::SampleFormat::I32 => "s32le",
            cpal::SampleFormat::F64 => "f64le",
            _ => {
                return Err(io::Error::other(
                    "Unsupported Windows loopback sample format",
                ));
            }
        };
        if !(1..=8).contains(&config.channels) || !(8_000..=192_000).contains(&config.sample_rate) {
            return Err(io::Error::other(
                "Unsupported Windows loopback channel count or sample rate",
            ));
        }
        let frame_bytes = usize::from(config.channels) * native.sample_format().sample_size();
        let rate = config.sample_rate;
        let (packets, input) = mpsc::sync_channel(QUEUE);
        let (send_error, errors) = mpsc::sync_channel(1);
        let stream_error = send_error.clone();
        let capture_mute = if microphone { mute.clone() } else { None };
        let mut quiet_until = None;
        let device_clock = device_clock()?;
        let mut sample_clock = SampleClock::new(rate, DEVICE_JITTER);
        let xrun = Arc::new(AtomicBool::new(false));
        let capture_xrun = xrun.clone();
        let (capture_health, device_health) = (health.clone(), health.clone());
        let stream = device
            .build_input_stream_raw(
                config,
                native.sample_format(),
                move |data, info| {
                    // Windows stamps each block with the moment its first sample was played or
                    // heard. The callback's own time is of no use: it is the age of the device's
                    // position, not the present.
                    let captured = info.timestamp().capture;
                    let captured = captured.duration_since(cpal::StreamInstant::ZERO);
                    let bytes = data.bytes();
                    let frames = bytes.len() / frame_bytes;
                    // Bound each callback as well as the queue. Missing intervals become silence.
                    if frames > rate as usize / 2 {
                        capture_health.lose_block();
                    } else {
                        let length = Duration::from_secs_f64(frames as f64 / f64::from(rate));
                        let now = Instant::now();
                        let arrival = now.checked_sub(length).unwrap_or(now);
                        let time = device_clock.instant(captured, arrival);
                        let time = if capture_xrun.swap(false, Ordering::Relaxed) {
                            sample_clock.stamp_after_xrun(time, frames)
                        } else {
                            sample_clock.stamp(time, frames)
                        };
                        let mut data_bytes = bytes.to_vec();
                        if data.sample_format() == cpal::SampleFormat::I24 {
                            // CPAL right-aligns I24 in an i32. FFmpeg's s32 expects full-scale samples.
                            for sample in data_bytes.as_chunks_mut::<4>().0 {
                                sample.copy_within(..3, 1);
                                sample[0] = 0;
                            }
                        }
                        if let Some(mute) = &capture_mute {
                            mute.capture(&mut data_bytes, &mut quiet_until);
                        }
                        let packet = Packet {
                            time,
                            data: data_bytes,
                        };
                        capture_health.hand_on(&packets, packet);
                    }
                },
                move |error| {
                    if error.kind() == cpal::ErrorKind::Xrun {
                        xrun.store(true, Ordering::Relaxed);
                        device_health.device_glitch();
                    } else {
                        let source = if microphone { "microphone" } else { "playback" };
                        let _ = stream_error
                            .try_send(format!("Windows {source} capture failed: {error}"));
                    }
                },
                Some(Duration::from_secs(2)),
            )
            .map_err(io::Error::other)?;
        stream.play().map_err(io::Error::other)?;

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = format!(r"\\.\pipe\lith-audio-{}-{nonce}", std::process::id());
        let pipe = open_pipe(&path)?;
        let (start, origin) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let end = Arc::new(TimelineEnd::default());
        let worker_end = end.clone();
        let worker_mute = mute.clone();
        if follow_default {
            // Asking Windows can take long, so it must not hold up the sound.
            let (stopped, changed) = (stop.clone(), send_error.clone());
            thread::spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    let host = cpal::default_host();
                    let current = if microphone {
                        host.default_input_device()
                    } else {
                        host.default_output_device()
                    };
                    if current.and_then(|device| device.id().ok()).as_ref() != Some(&id) {
                        let _ = changed.try_send("Default Windows audio device changed".into());
                        break;
                    }
                    thread::sleep(Duration::from_secs(1));
                }
            });
        }
        let worker = thread::spawn(move || {
            let Ok(origin) = origin.recv() else { return };
            let timeline = Timeline::new(origin, rate, frame_bytes, health.clone());
            if let Err(error) = send_audio(
                pipe,
                &stopped,
                &worker_end,
                input,
                timeline,
                worker_mute,
                &health,
            ) && !stopped.load(Ordering::Relaxed)
            {
                let _ = send_error.try_send(error.to_string());
            }
        });
        Ok(Self {
            name,
            path,
            format,
            rate,
            channels: config.channels,
            _stream: stream,
            start: Some(start),
            end,
            stop,
            worker: Some(worker),
            errors,
            mute,
        })
    }

    pub fn start(&mut self, time: Instant) {
        if let Some(start) = self.start.take() {
            let _ = start.try_send(time);
        }
    }

    /// Send audio up to the end of a video of `length`, then close the encoder input.
    pub fn finish(&mut self, length: Duration) {
        self.end.set(length, self.rate);
        self.start.take();
        // A dead encoder never reads, so leave a stuck worker to the stop flag in `drop`.
        let deadline = Instant::now() + Duration::from_secs(2);
        while self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn error(&self) -> Option<String> {
        self.errors.try_recv().ok()
    }
}

impl Drop for AudioInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.start.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(mute) = &self.mute {
            mute.set_available(false);
        }
    }
}

/// One moment on both the clock that Windows stamps sound with and the one video uses.
fn device_clock() -> io::Result<DeviceClock> {
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    let (mut counter, mut frequency) = (0, 0);
    // Neither can fail since Windows XP, but a zero frequency must not divide.
    if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 || frequency <= 0 {
        return Err(io::Error::last_os_error());
    }
    let instant = Instant::now();
    if unsafe { QueryPerformanceCounter(&mut counter) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let nanos = counter as u128 * 1_000_000_000 / frequency as u128;
    Ok(DeviceClock {
        instant,
        device: Duration::new(
            (nanos / 1_000_000_000) as u64,
            (nanos % 1_000_000_000) as u32,
        ),
    })
}

fn open_pipe(path: &str) -> io::Result<File> {
    let path = crate::platform::wide_path(Path::new(path))?;
    // The owner and SYSTEM can connect. Keep the stream private to this local user.
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)(A;;GA;;;SY)"
        .encode_utf16()
        .chain([0])
        .collect();
    let mut descriptor = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let handle = unsafe {
        CreateNamedPipeW(
            path.as_ptr(),
            PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            0,
            0,
            &security,
        )
    };
    let result = if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_handle(handle) })
    };
    unsafe { LocalFree(descriptor) };
    result
}

fn send_audio(
    mut pipe: File,
    stop: &AtomicBool,
    end: &TimelineEnd,
    input: Receiver<Packet>,
    mut timeline: Timeline,
    mute: Option<Arc<MicrophoneMute>>,
    health: &SoundHealth,
) -> io::Result<()> {
    while !stop.load(Ordering::Relaxed) {
        if unsafe { ConnectNamedPipe(pipe.as_raw_handle(), null_mut()) } != 0 {
            break;
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_PIPE_CONNECTED) => break,
            Some(ERROR_PIPE_LISTENING) => thread::sleep(Duration::from_millis(10)),
            _ => return Err(error),
        }
    }
    let frames = timeline.rate as usize / 50;
    let mut block = vec![0; frames * timeline.frame_bytes];
    while !stop.load(Ordering::Relaxed) {
        let due = timeline.origin
            + Duration::from_secs_f64(
                (timeline.position as f64 + frames as f64) / f64::from(timeline.rate),
            )
            + Duration::from_millis(120);
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            thread::sleep(wait.min(Duration::from_millis(10)));
            continue;
        }
        let length = end.clip(&timeline, block.len());
        if length == 0 {
            break;
        }
        let late = Instant::now().saturating_duration_since(due);
        while timeline.pending.len() < QUEUE
            && let Ok(packet) = input.try_recv()
        {
            timeline.pending.push_back(packet);
        }
        health.waited(timeline.pending.len(), late);
        timeline.render(&mut block);
        let applied_mute = mute.as_ref().map(|mute| mute.apply(&mut block));
        let mut bytes = &block[..length];
        let deadline = Instant::now() + Duration::from_secs(5);
        while !bytes.is_empty() && !stop.load(Ordering::Relaxed) {
            match pipe.write(bytes)? {
                0 if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                0 => return Err(io::Error::other("FFmpeg stopped accepting Windows audio")),
                count => bytes = &bytes[count..],
            }
        }
        if bytes.is_empty()
            && let (Some(mute), Some(applied_mute)) = (&mute, applied_mute)
        {
            mute.acknowledge(applied_mute);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn ffmpeg_reads_windows_pcm_pipe() {
        let path = format!(r"\\.\pipe\lith-ffmpeg-test-{}", std::process::id());
        let pipe = open_pipe(&path).unwrap();
        let stop = AtomicBool::new(false);
        let (sender, input) = mpsc::sync_channel(QUEUE);
        let origin = Instant::now();
        sender
            .send(Packet {
                time: origin,
                data: vec![42; 320],
            })
            .unwrap();
        thread::scope(|scope| {
            let audio_stop = &stop;
            let worker = scope.spawn(move || {
                send_audio(
                    pipe,
                    audio_stop,
                    &TimelineEnd::default(),
                    input,
                    Timeline::new(origin, 8000, 2, Arc::default()),
                    None,
                    &SoundHealth::default(),
                )
            });
            let mut command = tokio::process::Command::new("ffmpeg");
            command.args([
                "-v",
                "error",
                "-probesize",
                "32",
                "-analyzeduration",
                "1",
                "-f",
                "s16le",
                "-ar",
                "8000",
                "-ac",
                "1",
                "-i",
                &path,
                "-t",
                "0.02",
                "-f",
                "s16le",
                "-",
            ]);
            let output = crate::platform::media_output(&mut command, Duration::from_secs(10));
            stop.store(true, Ordering::Relaxed);
            // FFmpeg can close its input as soon as its output duration is met.
            let _ = worker.join().unwrap();
            let output = output.unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stdout, [42; 320]);
        });
    }

    /// The whole way of the sound on Windows but the device: stamped blocks, the queue, the pipe
    /// and FFmpeg, while clips are being exported beside it.
    #[test]
    fn exports_do_not_tear_the_sound_that_is_recorded() {
        const RATE: u32 = 48_000;
        const BLOCK: usize = 480;
        const SECONDS: u32 = 6;
        let dir = std::env::temp_dir().join(format!("lith-sound-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = format!(r"\\.\pipe\lith-sound-test-{}", std::process::id());
        let pipe = open_pipe(&path).unwrap();
        let stop = AtomicBool::new(false);
        let health = Arc::new(SoundHealth::default());
        let (sender, input) = mpsc::sync_channel(QUEUE);
        let clock = device_clock().unwrap();
        let origin = clock.instant;
        thread::scope(|scope| {
            let (stop, health, clock) = (&stop, &health, &clock);
            scope.spawn(move || {
                let mut samples = SampleClock::new(RATE, DEVICE_JITTER);
                for block in 0..(RATE * SECONDS) as usize / BLOCK {
                    let played = Duration::from_millis(block as u64 * 10);
                    let due = origin + played + Duration::from_millis(10);
                    thread::sleep(due.saturating_duration_since(Instant::now()));
                    let arrival = Instant::now() - Duration::from_millis(10);
                    let time = clock.instant(clock.device + played, arrival);
                    let data = vec![42; BLOCK * 2];
                    let time = samples.stamp(time, BLOCK);
                    health.hand_on(&sender, Packet { time, data });
                }
            });
            let worker = scope.spawn(move || {
                let timeline = Timeline::new(origin, RATE, 2, health.clone());
                send_audio(
                    pipe,
                    stop,
                    &TimelineEnd::default(),
                    input,
                    timeline,
                    None,
                    health,
                )
            });
            // Clips are joined and checked over and over, like quick saves in a row.
            let exports = scope.spawn(|| {
                let mut count = 0;
                while origin.elapsed() < Duration::from_secs(u64::from(SECONDS)) {
                    let mut export = crate::platform::background_tool("ffmpeg");
                    export
                        .args("-v error -f lavfi -i testsrc=s=1280x720:r=60:d=2".split(' '))
                        .args("-c:v libx264 -preset ultrafast -y".split(' '))
                        .arg(dir.join("export.mp4"));
                    let output =
                        crate::platform::media_output(&mut export, Duration::from_secs(20))
                            .unwrap();
                    assert!(
                        output.status.success(),
                        "export failed: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    count += 1;
                }
                count
            });
            let seconds = (SECONDS - 1).to_string();
            let mut encoder = crate::platform::background_tool("ffmpeg");
            encoder
                .args(
                    "-v error -probesize 32 -analyzeduration 1 -f s16le -ar 48000 -ac 1".split(' '),
                )
                .args(["-i", &path, "-t", &seconds, "-f", "s16le", "-"]);
            let recorded = crate::platform::media_output(&mut encoder, Duration::from_secs(30));
            let exports = exports.join().unwrap();
            stop.store(true, Ordering::Relaxed);
            let _ = worker.join().unwrap();
            let recorded = recorded.unwrap();
            assert!(
                recorded.status.success(),
                "recording failed: {}",
                String::from_utf8_lossy(&recorded.stderr)
            );
            let recorded = recorded.stdout;
            let report = health.report();
            eprintln!("{exports} exports beside the recording: {report:?}");
            assert!(exports > 0);
            assert_eq!(recorded.len(), (RATE * (SECONDS - 1)) as usize * 2);
            assert_eq!(recorded.iter().filter(|sample| **sample != 42).count(), 0);
            assert_eq!((report.gaps, report.lost), (0, 0));
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn private_pipe_delivers_paced_bytes() {
        let path = format!(r"\\.\pipe\lith-audio-test-{}", std::process::id());
        let pipe = open_pipe(&path).unwrap();
        let mut reader = File::open(path).unwrap();
        let stop = AtomicBool::new(false);
        let (sender, input) = mpsc::sync_channel(QUEUE);
        let origin = Instant::now();
        sender
            .send(Packet {
                time: origin,
                data: vec![42; 320],
            })
            .unwrap();
        thread::scope(|scope| {
            let audio_stop = &stop;
            let worker = scope.spawn(move || {
                send_audio(
                    pipe,
                    audio_stop,
                    &TimelineEnd::default(),
                    input,
                    Timeline::new(origin, 8000, 2, Arc::default()),
                    None,
                    &SoundHealth::default(),
                )
            });
            let mut output = [0; 320];
            let read = reader.read_exact(&mut output);
            stop.store(true, Ordering::Relaxed);
            worker.join().unwrap().unwrap();
            read.unwrap();
            assert_eq!(output, [42; 320]);
        });
    }
}
