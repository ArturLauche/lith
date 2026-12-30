use super::audio_timeline::{
    JITTER, MicrophoneMute, Packet, SampleClock, SoundHealth, Timeline, TimelineEnd,
};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const FRAMES: usize = RATE as usize / 50;
const FRAME_BYTES: usize = CHANNELS as usize * 2;
const BLOCK_BYTES: usize = FRAMES * FRAME_BYTES;
/// Two seconds of sound, as long as video may wait for an encoder that is held up.
const QUEUE: usize = 100;
const LEAD: Duration = Duration::from_millis(120);
const RECONNECT: Duration = Duration::from_secs(1);
/// Sources deliver samples even while nothing plays, so a pause this long is a fault.
const STALLED: Duration = Duration::from_secs(2);

/// Fails instead of waiting forever for a source that is open but no longer delivers.
struct Prompt<T>(T);

impl<T: AsRawFd> Prompt<T> {
    /// How long ago the sound that was read last was heard, going by what still waits behind it.
    fn age(&self) -> Duration {
        let mut waiting: libc::c_int = 0;
        // It stays zero if the pipe cannot tell.
        unsafe { libc::ioctl(self.0.as_raw_fd(), libc::FIONREAD, &mut waiting) };
        let bytes = BLOCK_BYTES + waiting.max(0) as usize;
        Duration::from_secs_f64(bytes as f64 / FRAME_BYTES as f64 / f64::from(RATE))
    }
}

impl<T: Read + AsRawFd> Read for Prompt<T> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut pipe = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        match unsafe { libc::poll(&mut pipe, 1, STALLED.as_millis() as i32) } {
            0 => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Audio capture stopped delivering sound",
            )),
            -1 => Err(io::Error::last_os_error()),
            _ => self.0.read(buffer),
        }
    }
}

/// Untimed PCM aligned to the first video frame and fed to the encoder through a FIFO.
pub(super) struct AudioInput {
    pub name: String,
    pub path: PathBuf,
    pub format: &'static str,
    pub rate: u32,
    pub channels: u16,
    child: Arc<Mutex<Option<Child>>>,
    connected: Arc<AtomicBool>,
    start: Option<SyncSender<Instant>>,
    end: Arc<TimelineEnd>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
    errors: Receiver<String>,
}

impl AudioInput {
    /// Capture a PulseAudio source: a microphone or a playback monitor.
    pub fn open(
        source: &str,
        dir: &Path,
        mute: Arc<MicrophoneMute>,
        health: Arc<SoundHealth>,
    ) -> io::Result<Self> {
        let mut command = crate::platform::tool("ffmpeg");
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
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
        Self::from_command(source, dir, mute, health, command)
    }

    fn from_command(
        name: &str,
        dir: &Path,
        mute: Arc<MicrophoneMute>,
        health: Arc<SoundHealth>,
        mut command: Command,
    ) -> io::Result<Self> {
        command.stdout(Stdio::piped()).stderr(Stdio::inherit());
        let child = Arc::new(Mutex::new(Some(command.spawn()?)));
        let connected = Arc::new(AtomicBool::new(false));
        let source = child.clone();
        let reader_connected = connected.clone();
        let reader_mute = mute.clone();
        let reader_health = health.clone();
        Self::from_reader(
            name,
            dir,
            mute,
            child,
            connected,
            health,
            move |stop, packets, errors| {
                loop {
                    let stdout = source
                        .lock()
                        .unwrap()
                        .as_mut()
                        .and_then(|c| c.stdout.take());
                    let result = stdout.map_or_else(
                        || Err(io::Error::other("Audio capture has no output")),
                        |stdout| {
                            read_source(
                                Prompt(stdout),
                                stop,
                                &reader_mute,
                                &reader_connected,
                                &packets,
                                &reader_health,
                            )
                        },
                    );
                    reader_connected.store(false, Ordering::Relaxed);
                    if let Err(error) = result {
                        let _ = errors.try_send(error.to_string());
                    }
                    // Audio servers restart and devices return, so keep trying while silence is sent.
                    let retry = Instant::now() + RECONNECT;
                    while Instant::now() < retry {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                    let mut child = source.lock().unwrap();
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(mut old) = child.take() {
                        let _ = old.kill();
                        let _ = old.wait();
                    }
                    *child = command.spawn().ok();
                }
            },
        )
    }

    #[cfg(target_os = "linux")]
    pub fn from_app_chunks(
        dir: &Path,
        chunks: Receiver<super::app_capture::PcmChunk>,
        health: Arc<SoundHealth>,
    ) -> io::Result<Self> {
        let reader_health = health.clone();
        Self::from_reader(
            "Selected applications",
            dir,
            MicrophoneMute::new(false),
            Arc::default(),
            Arc::default(),
            health,
            move |stop, packets, errors| {
                if let Err(error) = read_app_chunks(chunks, stop, packets, &reader_health) {
                    let _ = errors.try_send(error.to_string());
                }
            },
        )
    }

    fn from_reader(
        name: &str,
        dir: &Path,
        mute: Arc<MicrophoneMute>,
        child: Arc<Mutex<Option<Child>>>,
        connected: Arc<AtomicBool>,
        health: Arc<SoundHealth>,
        read: impl FnOnce(&AtomicBool, SyncSender<Packet>, SyncSender<String>) + Send + 'static,
    ) -> io::Result<Self> {
        let (packets, input) = mpsc::sync_channel(QUEUE);
        let (reader_error, errors) = mpsc::sync_channel(1);
        let writer_error = reader_error.clone();
        let stop = Arc::new(AtomicBool::new(false));
        // Built first so that every early return below kills and joins what already started.
        let mut audio = Self {
            name: match name {
                "@DEFAULT_SOURCE@" => "Default microphone".into(),
                "@DEFAULT_MONITOR@" => "Default output".into(),
                name => name.into(),
            },
            path: PathBuf::new(),
            format: "s16le",
            rate: RATE,
            channels: CHANNELS,
            child,
            connected,
            start: None,
            end: Arc::default(),
            stop: stop.clone(),
            reader: None,
            writer: None,
            errors,
        };
        audio.path = create_fifo(dir)?;
        let reader_stop = stop.clone();
        audio.reader = Some(
            thread::Builder::new()
                .name("lith-audio-read".into())
                .spawn(move || read(&reader_stop, packets, reader_error))?,
        );
        let initial = input
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| io::Error::other("Audio capture produced no samples during startup"))?;
        let (start, origin) = mpsc::sync_channel(1);
        audio.start = Some(start);
        let path = audio.path.clone();
        let end = audio.end.clone();
        audio.writer = Some(
            thread::Builder::new()
                .name("lith-audio-write".into())
                .spawn(move || {
                    let Ok(origin) = origin.recv() else { return };
                    if let Err(error) =
                        send_audio(path, &stop, &end, input, initial, origin, &mute, health)
                        && !stop.load(Ordering::Relaxed)
                    {
                        let _ = writer_error.try_send(error.to_string());
                    }
                })?,
        );
        Ok(audio)
    }

    pub fn start(&mut self, time: Instant) {
        if let Some(start) = self.start.take() {
            let _ = start.try_send(time);
        }
    }

    /// Whether the source delivered samples since it last failed.
    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    /// Send audio up to the end of a video of `length`, then close the encoder input.
    pub fn finish(&mut self, length: Duration) {
        self.end.set(length, self.rate);
        self.start.take();
        // A dead encoder never reads, so leave a stuck writer to the stop flag in `drop`.
        let deadline = Instant::now() + Duration::from_secs(2);
        while self
            .writer
            .as_ref()
            .is_some_and(|writer| !writer.is_finished())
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
        if let Some(child) = self.child.lock().unwrap().as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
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
    health: &SoundHealth,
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
                    Ok(()) => {}
                    Err(mpsc::TrySendError::Full(_)) => health.lose_block(),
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
        let path = dir.join(format!(
            "audio-{}-{nonce}-{attempt}.pcm",
            std::process::id()
        ));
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
        "Could not create a unique audio pipe",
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
    mut source: Prompt<impl Read + AsRawFd>,
    stop: &AtomicBool,
    mute: &MicrophoneMute,
    connected: &AtomicBool,
    packets: &SyncSender<Packet>,
    health: &SoundHealth,
) -> io::Result<()> {
    let mut block = vec![0; BLOCK_BYTES];
    let mut clock = SampleClock::new(RATE, JITTER);
    let mut quiet_until = None;
    while !stop.load(Ordering::Relaxed) {
        match source.read_exact(&mut block) {
            Ok(()) => {
                let heard = Instant::now() - source.age();
                mute.capture(&mut block, &mut quiet_until, heard);
                connected.store(true, Ordering::Relaxed);
                let time = clock.stamp(heard, FRAMES);
                // Dropping a late packet leaves a timestamped gap for Timeline to pad.
                health.hand_on(
                    packets,
                    Packet {
                        time,
                        data: block.clone(),
                    },
                );
            }
            Err(_error) if stop.load(Ordering::Relaxed) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(io::Error::other("Audio capture stopped unexpectedly"));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn send_audio(
    path: PathBuf,
    stop: &AtomicBool,
    end: &TimelineEnd,
    input: Receiver<Packet>,
    initial: Packet,
    origin: Instant,
    mute: &MicrophoneMute,
    health: Arc<SoundHealth>,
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
    let mut timeline = Timeline::new(origin, RATE, FRAME_BYTES, health.clone());
    timeline.pending.push_back(initial);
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
        let applied = mute.apply(&mut block);
        write_block(&mut pipe, &block[..length], stop)?;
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
                return Err(io::Error::other("FFmpeg stopped accepting audio"));
            }
            Ok(written) => remaining = &remaining[written..],
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return Err(io::Error::other("FFmpeg stopped accepting audio"));
            }
            Err(error) => return Err(error),
        }
    }
    if remaining.is_empty() {
        Ok(())
    } else if stop.load(Ordering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Audio write stopped",
        ))
    } else {
        Err(io::Error::other("Audio pipe write stopped"))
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
            Arc::default(),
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
    #[ignore = "requires a private PipeWire graph with a playing lith-test sink"]
    fn isolated_monitor_capture_has_no_dropouts() {
        assert_eq!(std::env::var("LITH_ISOLATED_PIPEWIRE").as_deref(), Ok("1"));
        let root = root();
        let mute = MicrophoneMute::new(false);
        let mut input = AudioInput::open("lith-test.monitor", &root, mute, Arc::default()).unwrap();
        let output = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", input.format, "-ar"])
            .args([&input.rate.to_string(), "-ac", &input.channels.to_string()])
            .arg("-i")
            .arg(&input.path)
            .args(["-t", "10", "-f", "s16le", "pipe:1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        input.start(Instant::now());
        let output = output.wait_with_output().unwrap();
        assert!(output.status.success());
        // Skip startup, then look for silence or jumps in a steady tone.
        let samples: Vec<i16> = output.stdout[RATE as usize * FRAME_BYTES..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|frame| i16::from_le_bytes([frame[0], frame[1]]))
            .collect();
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak > 1000, "no tone: {peak}");
        // A 440 Hz tone moves at most 6% of its peak between samples.
        let jumps = samples
            .windows(2)
            .filter(|pair| pair[0].abs_diff(pair[1]) > peak / 10)
            .count();
        eprintln!("{} samples, {jumps} discontinuities", samples.len());
        assert_eq!(jumps, 0);
        drop(input);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_encoder_that_pauses_for_a_second_loses_no_sound() {
        let root = root();
        let health = Arc::new(SoundHealth::default());
        let source = health.clone();
        let mut input = AudioInput::from_reader(
            "test",
            &root,
            MicrophoneMute::new(false),
            Arc::default(),
            Arc::default(),
            health.clone(),
            move |stop, packets, _| {
                let mut time = Instant::now();
                while !stop.load(Ordering::Relaxed) {
                    let data = vec![42; BLOCK_BYTES];
                    source.hand_on(&packets, Packet { time, data });
                    time += Duration::from_millis(20);
                    thread::sleep(time.saturating_duration_since(Instant::now()));
                }
            },
        )
        .unwrap();
        let path = input.path.clone();
        input.start(Instant::now() + Duration::from_millis(50));
        let mut reader = File::open(path).unwrap();
        let mut second = vec![0; RATE as usize * FRAME_BYTES];
        reader.read_exact(&mut second).unwrap();
        thread::sleep(Duration::from_secs(1));
        for _ in 0..2 {
            reader.read_exact(&mut second).unwrap();
            assert!(
                second.iter().all(|byte| *byte == 42),
                "{:?}",
                health.report()
            );
        }
        let report = health.report();
        assert_eq!((report.lost, report.gaps), (0, 0), "{report:?}");
        drop(input);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sound_that_waited_keeps_its_time_and_its_mute() {
        use std::io::Write;
        const WAITED: u32 = 10;
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer
            .write_all(&vec![42; BLOCK_BYTES * WAITED as usize])
            .unwrap();
        let mute = MicrophoneMute::new(true);
        mute.set_available(true);
        // Nobody read while the microphone was muted, and now it is live again.
        mute.request(false).unwrap();
        drop(writer);
        let (packets, input) = mpsc::sync_channel(QUEUE);
        let began = Instant::now();
        let end = read_source(
            Prompt(reader),
            &AtomicBool::new(false),
            &mute,
            &AtomicBool::new(false),
            &packets,
            &SoundHealth::default(),
        );
        assert!(end.is_err(), "the source has ended");
        drop(packets);
        let heard: Vec<_> = input.iter().collect();
        assert_eq!(heard.len(), WAITED as usize);
        assert!(began - heard[0].time > Duration::from_millis(190));
        for (index, packet) in heard.iter().enumerate() {
            assert_eq!(packet.data, [0; BLOCK_BYTES], "block {index}");
            let expected = heard[0].time + Duration::from_millis(20) * index as u32;
            assert_eq!(packet.time, expected, "block {index}");
        }
    }

    #[test]
    fn finishing_ends_at_the_video_length_and_survives_a_dead_encoder() {
        let root = root();
        let open = || {
            let mute = MicrophoneMute::new(false);
            AudioInput::from_command(
                "Synthetic",
                &root,
                mute,
                Arc::default(),
                synthetic_source(3),
            )
            .unwrap()
        };
        let mut unread = open();
        unread.start(Instant::now());
        let began = Instant::now();
        unread.finish(Duration::from_secs(1));
        drop(unread);
        assert!(began.elapsed() < Duration::from_secs(4));

        let mut input = open();
        let mut output = Command::new("cat")
            .arg(&input.path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = output.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).unwrap();
            bytes.len()
        });
        input.start(Instant::now());
        thread::sleep(Duration::from_millis(500));
        // Not a whole number of blocks, and later than what has been written so far.
        input.finish(Duration::from_millis(507));
        assert_eq!(reader.join().unwrap(), 507 * 48 * FRAME_BYTES);
        output.wait().unwrap();
        drop(input);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_source_that_hangs_is_reported_and_started_again() {
        let root = root();
        // Ten blocks and half of another, then nothing, with the pipe still open.
        let mut command = Command::new("sh");
        command.args(["-c", "head -c 40320 /dev/zero; exec sleep 60"]);
        let input = AudioInput::from_command(
            "Hanging microphone",
            &root,
            MicrophoneMute::new(false),
            Arc::default(),
            command,
        )
        .unwrap();
        let first = input.child.lock().unwrap().as_ref().unwrap().id();
        let error = input.errors.recv_timeout(Duration::from_secs(6)).unwrap();
        assert!(error.contains("stopped delivering"), "{error}");
        let deadline = Instant::now() + Duration::from_secs(6);
        while input.child.lock().unwrap().as_ref().map(Child::id) == Some(first) {
            assert!(Instant::now() < deadline, "never started again");
            thread::sleep(Duration::from_millis(20));
        }
        drop(input);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ended_source_streams_silence_until_it_returns() {
        let root = root();
        let mute = MicrophoneMute::new(false);
        let mut input = AudioInput::from_command(
            "Synthetic microphone",
            &root,
            mute,
            Arc::default(),
            synthetic_source(1),
        )
        .unwrap();
        let output = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", input.format, "-ar"])
            .args([&input.rate.to_string(), "-ac", &input.channels.to_string()])
            .arg("-i")
            .arg(&input.path)
            .args(["-t", "3.5", "-f", "s16le", "pipe:1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        input.start(Instant::now());
        let output = output.wait_with_output().unwrap();
        assert!(output.status.success());
        // Collapse 100 ms windows into alternating runs of tone and silence.
        let windows: Vec<bool> = output
            .stdout
            .as_chunks::<{ RATE as usize / 10 * FRAME_BYTES }>()
            .0
            .iter()
            .map(|window| rms(window) > 500.0)
            .collect();
        let runs: Vec<(bool, usize)> = windows
            .chunk_by(|a, b| a == b)
            .map(|run| (run[0], run.len()))
            .collect();
        // A held-up FFmpeg can tear a short hole into the tone, so look for the long silence.
        assert!(
            runs.windows(3)
                .any(|run| run[0].0 && !run[1].0 && run[1].1 >= 8 && run[2].0),
            "no silence between two tones: {runs:?}"
        );
        assert!(input.error().is_some());
        drop(input);
        fs::remove_dir_all(root).unwrap();
    }
}
