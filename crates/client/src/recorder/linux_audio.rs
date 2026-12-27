use super::audio_timeline::{MicrophoneMute, Packet, Timeline};
use std::collections::VecDeque;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const FRAMES: usize = RATE as usize / 50;
const FRAME_BYTES: usize = CHANNELS as usize * 2;
const BLOCK_BYTES: usize = FRAMES * FRAME_BYTES;
const QUEUE: usize = 8;
const LEAD: Duration = Duration::from_millis(120);

pub(super) struct AudioInput {
    pub name: String,
    pub path: PathBuf,
    pub format: &'static str,
    pub rate: u32,
    pub channels: u16,
    child: Child,
    start: Option<SyncSender<Instant>>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
    errors: Receiver<String>,
}

impl AudioInput {
    pub fn open(source: &str, dir: &Path, mute: Arc<MicrophoneMute>) -> io::Result<Self> {
        let mut command = Command::new("ffmpeg");
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-thread_queue_size",
            "32",
            "-f",
            "pulse",
            "-sample_rate",
            &RATE.to_string(),
            "-channels",
            &CHANNELS.to_string(),
            "-fragment_size",
            &BLOCK_BYTES.to_string(),
            "-i",
            source,
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "-ar",
            &RATE.to_string(),
            "-ac",
            &CHANNELS.to_string(),
            "pipe:1",
        ]);
        Self::from_command(source, dir, mute, command)
    }

    fn from_command(
        name: &str,
        dir: &Path,
        mute: Arc<MicrophoneMute>,
        mut command: Command,
    ) -> io::Result<Self> {
        let path = create_fifo(dir)?;
        command.stdout(Stdio::piped()).stderr(Stdio::inherit());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = fs::remove_file(path);
                return Err(error);
            }
        };
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(path);
            return Err(io::Error::other("Microphone capture ended during startup"));
        }
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(path);
            return Err(io::Error::other("Microphone capture has no PCM output"));
        };
        let (packets, input) = mpsc::sync_channel(QUEUE);
        let (send_error, errors) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let reader_stop = stop.clone();
        let reader_mute = mute.clone();
        let reader_error = send_error.clone();
        let reader = thread::spawn(move || {
            if let Err(error) = read_source(stdout, &reader_stop, &reader_mute, packets)
                && !reader_stop.load(Ordering::Relaxed)
            {
                let _ = reader_error.try_send(error.to_string());
            }
        });
        let initial = match input.recv_timeout(Duration::from_secs(2)) {
            Ok(packet) => packet,
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                let _ = fs::remove_file(path);
                return Err(io::Error::other(
                    "Microphone capture produced no PCM during startup",
                ));
            }
        };
        let (start, origin) = mpsc::sync_channel(1);
        let writer_stop = stop.clone();
        let writer_mute = mute.clone();
        let writer_error = send_error;
        let writer_path = path.clone();
        let writer = thread::spawn(move || {
            let Ok(origin) = origin.recv() else { return };
            if let Err(error) = send_audio(
                writer_path,
                &writer_stop,
                input,
                initial,
                origin,
                &writer_mute,
            ) && !writer_stop.load(Ordering::Relaxed)
            {
                let _ = writer_error.try_send(error.to_string());
            }
        });
        Ok(Self {
            name: if name == "@DEFAULT_SOURCE@" {
                "Default microphone".into()
            } else {
                name.into()
            },
            path,
            format: "s16le",
            rate: RATE,
            channels: CHANNELS,
            child,
            start: Some(start),
            stop,
            reader: Some(reader),
            writer: Some(writer),
            errors,
        })
    }

    pub fn start(&mut self, time: Instant) {
        if let Some(start) = self.start.take() {
            let _ = start.try_send(time);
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
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(target_os = "linux")]
pub(super) struct PcmInput {
    pub path: PathBuf,
    pub format: &'static str,
    pub rate: u32,
    pub channels: u16,
    start: Option<SyncSender<Instant>>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
    errors: Receiver<String>,
}

#[cfg(target_os = "linux")]
impl PcmInput {
    pub fn open(dir: &Path, chunks: Receiver<super::app_capture::PcmChunk>) -> io::Result<Self> {
        let path = create_fifo(dir)?;
        let (packets, input) = mpsc::sync_channel(QUEUE);
        let (send_error, errors) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let reader_stop = stop.clone();
        let reader_error = send_error.clone();
        let reader = match thread::Builder::new()
            .name("lith-app-audio-pcm".into())
            .spawn(move || {
                if let Err(error) = read_app_chunks(chunks, &reader_stop, packets)
                    && !reader_stop.load(Ordering::Relaxed)
                {
                    let _ = reader_error.try_send(error.to_string());
                }
            }) {
            Ok(reader) => reader,
            Err(error) => {
                let _ = fs::remove_file(path);
                return Err(error);
            }
        };
        let initial = match input.recv_timeout(Duration::from_secs(2)) {
            Ok(packet) => packet,
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                let _ = reader.join();
                let _ = fs::remove_file(path);
                return Err(io::Error::other(
                    "Selected application capture produced no PCM",
                ));
            }
        };
        let (start, origin) = mpsc::sync_channel(1);
        let writer_stop = stop.clone();
        let writer_error = send_error;
        let writer_path = path.clone();
        let mute = MicrophoneMute::new(false);
        mute.set_available(true);
        let writer_mute = mute;
        let writer = match thread::Builder::new()
            .name("lith-app-audio-fifo".into())
            .spawn(move || {
                let Ok(origin) = origin.recv() else { return };
                if let Err(error) = send_audio(
                    writer_path,
                    &writer_stop,
                    input,
                    initial,
                    origin,
                    &writer_mute,
                ) && !writer_stop.load(Ordering::Relaxed)
                {
                    let _ = writer_error.try_send(error.to_string());
                }
            }) {
            Ok(writer) => writer,
            Err(error) => {
                stop.store(true, Ordering::Relaxed);
                let _ = reader.join();
                let _ = fs::remove_file(path);
                return Err(error);
            }
        };
        Ok(Self {
            path,
            format: "s16le",
            rate: RATE,
            channels: CHANNELS,
            start: Some(start),
            stop,
            reader: Some(reader),
            writer: Some(writer),
            errors,
        })
    }

    pub fn start(&mut self, time: Instant) {
        if let Some(start) = self.start.take() {
            let _ = start.try_send(time);
        }
    }

    pub fn error(&self) -> Option<String> {
        self.errors.try_recv().ok()
    }
}

#[cfg(target_os = "linux")]
impl Drop for PcmInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.start.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(target_os = "linux")]
fn read_app_chunks(
    chunks: Receiver<super::app_capture::PcmChunk>,
    stop: &AtomicBool,
    packets: SyncSender<Packet>,
) -> io::Result<()> {
    while !stop.load(Ordering::Relaxed) {
        match chunks.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => {
                if chunk.samples.len() != FRAMES * CHANNELS as usize {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid selected application PCM block",
                    ));
                }
                let mut data = Vec::with_capacity(BLOCK_BYTES);
                for sample in chunk.samples {
                    data.extend_from_slice(&sample.to_le_bytes());
                }
                match packets.try_send(Packet {
                    time: chunk.timestamp,
                    data,
                }) {
                    Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
                    Err(mpsc::TrySendError::Disconnected(_)) => return Ok(()),
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("Selected application capture stopped"));
            }
        }
    }
    Ok(())
}

fn create_fifo(dir: &Path) -> io::Result<PathBuf> {
    for attempt in 0..100 {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = dir.join(format!("mic-{}-{nonce}-{attempt}.pcm", std::process::id()));
        let encoded = CString::new(path.as_os_str().as_bytes())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        if unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) } == 0 {
            return Ok(path);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Could not create a unique microphone pipe",
    ))
}

fn open_fifo(path: &Path, flags: i32) -> io::Result<File> {
    let encoded = CString::new(path.as_os_str().as_bytes())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let fd = unsafe { libc::open(encoded.as_ptr(), flags | libc::O_CLOEXEC, 0) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

fn read_source(
    mut source: impl Read,
    stop: &AtomicBool,
    mute: &MicrophoneMute,
    packets: SyncSender<Packet>,
) -> io::Result<()> {
    let mut block = vec![0; BLOCK_BYTES];
    while !stop.load(Ordering::Relaxed) {
        match source.read_exact(&mut block) {
            Ok(()) => {
                if mute.requested() {
                    block.fill(0);
                }
                // FFmpeg PCM has no capture timestamp, so receipt time is adjusted by one block.
                let now = Instant::now();
                let time = now.checked_sub(Duration::from_millis(20)).unwrap_or(now);
                if packets
                    .try_send(Packet {
                        time,
                        data: block.clone(),
                    })
                    .is_err()
                {
                    // Dropping a late packet leaves a timestamped gap for Timeline to pad.
                }
            }
            Err(_error) if stop.load(Ordering::Relaxed) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(io::Error::other("Microphone capture stopped unexpectedly"));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn send_audio(
    path: PathBuf,
    stop: &AtomicBool,
    input: Receiver<Packet>,
    initial: Packet,
    origin: Instant,
    mute: &MicrophoneMute,
) -> io::Result<()> {
    let mut pipe = loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        match open_fifo(&path, libc::O_WRONLY | libc::O_NONBLOCK) {
            Ok(pipe) => break pipe,
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    };
    let mut timeline = Timeline {
        origin,
        rate: RATE,
        frame_bytes: FRAME_BYTES,
        position: 0,
        pending: VecDeque::from([initial]),
    };
    let mut block = vec![0; BLOCK_BYTES];
    while !stop.load(Ordering::Relaxed) {
        let due = origin
            + Duration::from_secs_f64((timeline.position as f64 + FRAMES as f64) / f64::from(RATE))
            + LEAD;
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            thread::sleep(wait.min(Duration::from_millis(10)));
            continue;
        }
        for packet in input.try_iter().take(QUEUE) {
            if timeline.pending.len() < QUEUE {
                timeline.pending.push_back(packet);
            }
        }
        timeline.render(&mut block);
        let applied = mute.apply(&mut block);
        write_block(&mut pipe, &block, stop)?;
        mute.acknowledge(applied);
    }
    Ok(())
}

fn write_block(pipe: &mut File, block: &[u8], stop: &AtomicBool) -> io::Result<()> {
    let mut remaining = block;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !remaining.is_empty() && !stop.load(Ordering::Relaxed) {
        match pipe.write(remaining) {
            Ok(0) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            Ok(0) => {
                return Err(io::Error::other(
                    "FFmpeg stopped accepting microphone audio",
                ));
            }
            Ok(written) => remaining = &remaining[written..],
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return Err(io::Error::other(
                    "FFmpeg stopped accepting microphone audio",
                ));
            }
            Err(error) => return Err(error),
        }
    }
    if remaining.is_empty() {
        Ok(())
    } else if stop.load(Ordering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Microphone write stopped",
        ))
    } else {
        Err(io::Error::other("Microphone pipe write stopped"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn synthetic_source(duration: u32) -> Command {
        let mut command = Command::new("ffmpeg");
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-re",
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency=440:sample_rate={RATE}:duration={duration}"),
            "-ac",
            &CHANNELS.to_string(),
            "-f",
            "s16le",
            "-acodec",
            "pcm_s16le",
            "-ar",
            &RATE.to_string(),
            "pipe:1",
        ]);
        command
    }

    fn root() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "lith-linux-audio-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    fn rms(samples: &[u8]) -> f64 {
        let (samples, _) = samples.as_chunks::<2>();
        let sum = samples
            .iter()
            .map(|pair| {
                let sample = f64::from(i16::from_le_bytes(*pair));
                sample * sample
            })
            .sum::<f64>();
        (sum / samples.len() as f64).sqrt()
    }

    #[test]
    fn ffmpeg_pipe_tracks_live_mute_changes_and_stops_cleanly() {
        let root = root();
        let mute = MicrophoneMute::new(true);
        let mut input = AudioInput::from_command(
            "Synthetic microphone",
            &root,
            mute.clone(),
            synthetic_source(5),
        )
        .unwrap();
        mute.set_available(true);
        let mut output = Command::new("ffmpeg");
        output
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-f",
                input.format,
                "-ar",
                &input.rate.to_string(),
                "-ac",
                &input.channels.to_string(),
                "-i",
            ])
            .arg(&input.path)
            .args(["-t", "2.6", "-f", "s16le", "pipe:1"])
            .stdout(Stdio::piped());
        let output = output.spawn().unwrap();
        let origin = Instant::now();
        input.start(origin);
        let requested = mute.clone();
        let toggles = thread::spawn(move || {
            thread::sleep(Duration::from_millis(650));
            requested.request(false).unwrap();
            thread::sleep(Duration::from_millis(600));
            requested.request(true).unwrap();
            thread::sleep(Duration::from_millis(600));
            requested.request(false).unwrap();
        });
        let output = output.wait_with_output().unwrap();
        toggles.join().unwrap();
        assert!(output.status.success());
        assert!(output.stdout.len() > BLOCK_BYTES * 120);
        let window = RATE as usize / 10 * FRAME_BYTES;
        assert_eq!(rms(&output.stdout[window * 2..window * 5]), 0.0);
        assert!(rms(&output.stdout[window * 8..window * 11]) > 500.0);
        assert_eq!(rms(&output.stdout[window * 14..window * 17]), 0.0);
        assert!(rms(&output.stdout[window * 21..window * 24]) > 500.0);
        let before_drop = Instant::now();
        drop(input);
        assert!(before_drop.elapsed() < Duration::from_secs(1));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ended_source_keeps_the_fifo_streaming_silence() {
        let root = root();
        let mute = MicrophoneMute::new(false);
        let mut input = AudioInput::from_command(
            "Synthetic microphone",
            &root,
            mute.clone(),
            synthetic_source(1),
        )
        .unwrap();
        mute.set_available(true);
        let mut output = Command::new("ffmpeg");
        output
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-f",
                input.format,
                "-ar",
                &input.rate.to_string(),
                "-ac",
                &input.channels.to_string(),
                "-i",
            ])
            .arg(&input.path)
            .args(["-t", "1.8", "-f", "s16le", "pipe:1"])
            .stdout(Stdio::piped());
        let output = output.spawn().unwrap();
        input.start(Instant::now());
        let output = output.wait_with_output().unwrap();
        assert!(output.status.success());
        let window = RATE as usize / 10 * FRAME_BYTES;
        assert!(rms(&output.stdout[window * 2..window * 5]) > 500.0);
        assert_eq!(rms(&output.stdout[window * 13..window * 17]), 0.0);
        assert!(input.error().is_some());
        drop(input);
        fs::remove_dir_all(root).unwrap();
    }
}
