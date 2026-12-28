use super::app_audio;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const FRAMES: usize = 960;
const SAMPLES: usize = FRAMES * 2;
const MAX_TAPS: usize = 8;
/// Blocks buffered per application before mixing, so uneven delivery does not cause dropouts.
const PREBUFFER: usize = 3;
const MAX_BUFFERED: usize = 8;
const PERIOD: Duration = Duration::from_millis(20);
const RECONNECT: Duration = Duration::from_millis(250);
const STATUS_INTERVAL: Duration = Duration::from_secs(1);
const DISCOVERY_STALE_AFTER: Duration = Duration::from_secs(2);

pub(crate) struct PcmChunk {
    pub timestamp: Instant,
    pub samples: Vec<i16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceStatus {
    pub active_applications: Vec<String>,
    pub unavailable_applications: Vec<String>,
    pub warning: Option<String>,
}

pub(crate) struct Capture {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    resolver: Option<JoinHandle<()>>,
}

impl Capture {
    pub(crate) fn start(
        selected: Vec<String>,
    ) -> io::Result<(Self, Receiver<PcmChunk>, Receiver<SourceStatus>)> {
        let selected = selected
            .into_iter()
            .filter(|id| !id.is_empty())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut selected = selected;
        selected.sort_unstable();

        let (pcm_tx, pcm_rx) = mpsc::sync_channel(8);
        let (status_tx, status_rx) = mpsc::sync_channel(16);
        let (resolved_tx, resolved_rx) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let resolver_stop = stop.clone();
        let resolve_selected = !selected.is_empty();
        let resolver = thread::Builder::new()
            .name("lith-app-audio-discovery".into())
            .spawn(move || resolve(resolved_tx, resolver_stop, resolve_selected))?;
        let thread_stop = stop.clone();
        let worker = match thread::Builder::new()
            .name("lith-app-audio".into())
            .spawn(move || run(selected, pcm_tx, status_tx, resolved_rx, thread_stop))
        {
            Ok(worker) => worker,
            Err(error) => {
                stop.store(true, Ordering::Relaxed);
                let _ = resolver.join();
                return Err(error);
            }
        };
        Ok((
            Self {
                stop,
                worker: Some(worker),
                resolver: Some(resolver),
            },
            pcm_rx,
            status_rx,
        ))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(resolver) = self.resolver.take() {
            let _ = resolver.join();
        }
    }
}

/// Releases one block per mixer tick once enough are queued to ride out delivery jitter.
#[derive(Default)]
struct JitterBuffer {
    blocks: VecDeque<[i16; SAMPLES]>,
    primed: bool,
}

impl JitterBuffer {
    fn push(&mut self, block: [i16; SAMPLES]) {
        self.blocks.push_back(block);
        if self.blocks.len() > MAX_BUFFERED {
            self.blocks.drain(..self.blocks.len() - PREBUFFER);
        }
    }

    fn pop(&mut self) -> Option<[i16; SAMPLES]> {
        self.primed |= self.blocks.len() >= PREBUFFER;
        let block = self.primed.then(|| self.blocks.pop_front()).flatten();
        self.primed = block.is_some();
        block
    }
}

struct Tap {
    app_id: String,
    child: Child,
    frames: Receiver<[i16; SAMPLES]>,
    buffer: JitterBuffer,
    reader_alive: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

impl Tap {
    fn start(app_id: &str, serial: u64) -> io::Result<Self> {
        let mut child = Command::new("pw-record")
            .args([
                "--raw",
                "--rate=48000",
                "--channels=2",
                "--format=s16",
                "--latency=20ms",
                "--target",
            ])
            .arg(serial.to_string())
            .arg("--properties=node.dont-fallback=true node.dont-reconnect=true")
            .arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("pw-record did not provide its raw audio output"))?;
        let (frames_tx, frames_rx) = mpsc::sync_channel(MAX_BUFFERED);
        let reader_alive = Arc::new(AtomicBool::new(true));
        let thread_alive = reader_alive.clone();
        let reader = thread::Builder::new()
            .name(format!("lith-app-tap-{serial}"))
            .spawn(move || read_frames(stdout, frames_tx, thread_alive));
        let reader = match reader {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        Ok(Self {
            app_id: app_id.to_owned(),
            child,
            frames: frames_rx,
            buffer: JitterBuffer::default(),
            reader_alive,
            reader: Some(reader),
        })
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn read_frames(mut stdout: impl Read, sender: SyncSender<[i16; SAMPLES]>, alive: Arc<AtomicBool>) {
    let mut bytes = [0u8; SAMPLES * 2];
    loop {
        if stdout.read_exact(&mut bytes).is_err() {
            break;
        }
        let mut samples = [0i16; SAMPLES];
        let (pairs, _) = bytes.as_chunks::<2>();
        for (sample, pair) in samples.iter_mut().zip(pairs) {
            *sample = i16::from_le_bytes(*pair);
        }
        match sender.try_send(samples) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
            Err(mpsc::TrySendError::Disconnected(_)) => break,
        }
    }
    alive.store(false, Ordering::Relaxed);
}

fn resolve(
    sender: SyncSender<Result<Vec<app_audio::Application>, String>>,
    stop: Arc<AtomicBool>,
    enabled: bool,
) {
    while enabled && !stop.load(Ordering::Relaxed) {
        let result = app_audio::watch(|applications| {
            let _ = sender.try_send(Ok(applications));
            !stop.load(Ordering::Relaxed)
        });
        if let Err(error) = result {
            let _ = sender.try_send(Err(error));
        }
        thread::sleep(RECONNECT);
    }
}

fn run(
    selected: Vec<String>,
    pcm: SyncSender<PcmChunk>,
    status: SyncSender<SourceStatus>,
    resolved: Receiver<Result<Vec<app_audio::Application>, String>>,
    stop: Arc<AtomicBool>,
) {
    let mut due = Instant::now();
    let mut next_status = Instant::now();
    let mut last_resolution = Instant::now();
    let mut taps = HashMap::<(String, u64), Tap>::new();
    let mut discovery_stale = false;
    let mut overflow = false;

    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let mut latest = None;
        while let Ok(update) = resolved.try_recv() {
            latest = Some(update);
        }
        if let Some(Ok(applications)) = latest {
            overflow = refresh_taps(&selected, applications, &mut taps);
            last_resolution = now;
            discovery_stale = false;
        }
        if !selected.is_empty() && now.duration_since(last_resolution) >= DISCOVERY_STALE_AFTER {
            taps.clear();
            discovery_stale = true;
        }
        taps.retain(|_, tap| {
            matches!(tap.child.try_wait(), Ok(None)) && tap.reader_alive.load(Ordering::Relaxed)
        });

        if now >= due {
            let mut mixed = [0i32; SAMPLES];
            for tap in taps.values_mut() {
                while let Ok(samples) = tap.frames.try_recv() {
                    tap.buffer.push(samples);
                }
                if let Some(samples) = tap.buffer.pop() {
                    mix_into(&mut mixed, &samples);
                }
            }
            let mut samples = Vec::with_capacity(SAMPLES);
            samples.extend(
                mixed
                    .into_iter()
                    .map(|sample| sample.clamp(i16::MIN as i32, i16::MAX as i32) as i16),
            );
            let _ = pcm.try_send(PcmChunk {
                timestamp: due.checked_sub(PERIOD * PREBUFFER as u32).unwrap_or(due),
                samples,
            });
            // Catch up after a short stall; skipping ticks would drop buffered audio.
            due = if now.duration_since(due) > PERIOD * MAX_BUFFERED as u32 {
                now + PERIOD
            } else {
                due + PERIOD
            };
        }

        if now >= next_status {
            let current = make_status(&selected, &taps, discovery_stale, overflow);
            let _ = status.try_send(current);
            next_status = now + STATUS_INTERVAL;
        }

        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            thread::sleep(wait.min(Duration::from_millis(5)));
        }
    }
}

/// Start and stop taps to match the selection. Returns whether streams exceeded the tap limit.
fn refresh_taps(
    selected: &[String],
    applications: Vec<app_audio::Application>,
    taps: &mut HashMap<(String, u64), Tap>,
) -> bool {
    let by_id = applications
        .into_iter()
        .filter(|application| application.stable)
        .map(|application| (application.id.clone(), application))
        .collect::<HashMap<_, _>>();
    let mut desired = Vec::new();
    for app_id in selected {
        let Some(application) = by_id.get(app_id) else {
            continue;
        };
        if !application.stable || application.serials.len() != application.streams.len() {
            continue;
        }
        desired.extend(
            application
                .serials
                .iter()
                .copied()
                .map(|serial| (app_id.clone(), serial)),
        );
    }
    let overflow = desired.len() > MAX_TAPS;
    desired.truncate(MAX_TAPS);
    let wanted = desired.iter().cloned().collect::<HashSet<_>>();
    taps.retain(|key, _| wanted.contains(key));
    for (app_id, serial) in desired {
        let key = (app_id.clone(), serial);
        if let std::collections::hash_map::Entry::Vacant(entry) = taps.entry(key) {
            // A failed tap is retried on the next refresh and reported as unavailable until then.
            if let Ok(tap) = Tap::start(&app_id, serial) {
                entry.insert(tap);
            }
        }
    }
    overflow
}

fn mix_into(destination: &mut [i32], source: &[i16; SAMPLES]) {
    for (dst, sample) in destination.iter_mut().zip(source) {
        *dst += i32::from(*sample);
    }
}

fn make_status(
    selected: &[String],
    taps: &HashMap<(String, u64), Tap>,
    discovery_stale: bool,
    overflow: bool,
) -> SourceStatus {
    let active = taps
        .values()
        .map(|tap| tap.app_id.clone())
        .collect::<HashSet<_>>();
    let unavailable = selected
        .iter()
        .filter(|id| discovery_stale || !active.contains(*id))
        .cloned()
        .collect::<Vec<_>>();
    let mut active_applications = active.into_iter().collect::<Vec<_>>();
    active_applications.sort();
    let warning = discovery_stale
        .then(|| {
            "PipeWire application discovery is stale; selected capture stopped and recording silence."
                .to_owned()
        })
        .or_else(|| {
            selected
                .is_empty()
                .then(|| "Selected application allowlist is empty; recording silence.".into())
        })
        .or_else(|| {
            (!unavailable.is_empty()).then(|| {
                format!(
                    "Selected application audio unavailable: {}. Recording silence for those sources.",
                    unavailable.join(", ")
                )
            })
        })
        .or_else(|| {
            overflow.then(|| {
                format!("Selected applications opened more than {MAX_TAPS} streams; the rest are not recorded.")
            })
        });
    SourceStatus {
        active_applications,
        unavailable_applications: unavailable,
        warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::Write;
    use std::process::Command;
    use std::time::SystemTime;

    const RATE: u32 = 48_000;

    #[test]
    fn selected_application_status_is_silent_and_explicit_when_missing() {
        let status = make_status(&["missing.app".into()], &HashMap::new(), false, false);
        assert_eq!(status.unavailable_applications, ["missing.app"]);
        assert!(
            status
                .warning
                .as_deref()
                .unwrap()
                .contains("Recording silence")
        );
    }

    #[test]
    fn stale_discovery_stops_selected_capture() {
        let status = make_status(&["selected.app".into()], &HashMap::new(), true, false);
        assert_eq!(status.unavailable_applications, ["selected.app"]);
        assert!(
            status
                .warning
                .as_deref()
                .unwrap()
                .contains("discovery is stale")
        );
    }

    #[test]
    fn empty_allowlist_is_silence_with_warning() {
        let status = make_status(&[], &HashMap::new(), false, false);
        assert!(status.active_applications.is_empty());
        assert!(
            status
                .warning
                .as_deref()
                .unwrap()
                .contains("allowlist is empty")
        );
    }

    #[test]
    fn jitter_buffer_loses_nothing_with_uneven_delivery() {
        for quantum in [256u32, 512, 1024, 2048] {
            let mut buffer = JitterBuffer::default();
            let (mut received, mut next, mut played) = (0, 0i16, Vec::new());
            for tick in 1..=500u32 {
                // Whole quanta that arrived by this 960-frame tick.
                let arrived = tick * FRAMES as u32 / quantum * quantum;
                while received + FRAMES as u32 <= arrived {
                    buffer.push([next; SAMPLES]);
                    next += 1;
                    received += FRAMES as u32;
                }
                played.push(buffer.pop().map(|block| block[0]));
            }
            let first = played.iter().position(Option::is_some).unwrap();
            assert!(first <= 6);
            for (index, block) in played[first..].iter().enumerate() {
                assert_eq!(*block, Some(index as i16), "quantum {quantum}");
            }
        }
        let mut buffer = JitterBuffer::default();
        (0..100).for_each(|block| buffer.push([block; SAMPLES]));
        assert!(buffer.blocks.len() <= MAX_BUFFERED);
        assert_eq!(buffer.blocks.back().unwrap()[0], 99);
    }

    #[test]
    fn mixer_sums_stereo_samples_before_clipping() {
        let mut mixed = [0i32; SAMPLES];
        let source = [20_000i16; SAMPLES];
        mix_into(&mut mixed, &source);
        mix_into(&mut mixed, &source);
        assert!(mixed.iter().all(|sample| *sample == 40_000));
        assert_eq!(
            mixed[0].clamp(i16::MIN as i32, i16::MAX as i32),
            i16::MAX as i32
        );
    }

    #[test]
    #[ignore = "requires a private PipeWire graph and pw-cat"]
    fn isolated_selected_stream_stays_isolated_across_loss_and_restart() {
        assert_eq!(std::env::var("LITH_ISOLATED_PIPEWIRE").as_deref(), Ok("1"));
        let temporary = std::env::temp_dir().canonicalize().unwrap();
        for key in ["XDG_RUNTIME_DIR", "PIPEWIRE_RUNTIME_DIR"] {
            let runtime = std::env::var_os(key).expect("private PipeWire runtime required");
            assert!(
                std::path::Path::new(&runtime)
                    .canonicalize()
                    .unwrap()
                    .starts_with(&temporary)
            );
        }
        assert!(std::env::var_os("PIPEWIRE_REMOTE").is_none());
        let root = std::env::temp_dir().join(format!(
            "lith-app-capture-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let _cleanup = TestDir(root.clone());
        let tone_a = root.join("tone-a.raw");
        let tone_b = root.join("tone-b.raw");
        write_tone(&tone_a, 440.0);
        write_tone(&tone_b, 880.0);

        let mut sources = TestChildren(Vec::new());
        sources
            .0
            .push(start_source("org.test.tone-a", "ToneA", &tone_a));
        sources
            .0
            .push(start_source("org.test.tone-b", "ToneB", &tone_b));
        thread::sleep(Duration::from_secs(1));

        let (capture, chunks, statuses) = Capture::start(vec!["org.test.tone-a".into()]).unwrap();
        wait_status(&statuses, Duration::from_secs(3), |status| {
            status
                .active_applications
                .contains(&"org.test.tone-a".into())
        })
        .unwrap();
        while chunks.try_recv().is_ok() {}
        let selected = collect(&chunks, Duration::from_secs(2));
        let selected_440 = tone_energy(&selected, 440.0);
        let forbidden_880 = tone_energy(&selected, 880.0);
        eprintln!(
            "isolated capture samples={} selected440={selected_440} forbidden880={forbidden_880} statuses={:?}",
            selected.len(),
            statuses.try_iter().collect::<Vec<_>>()
        );
        assert!(selected_440 > 1_000.0);
        let mut silence = selected
            .chunk_by(|a, b| (*a == 0) == (*b == 0))
            .filter(|run| run[0] == 0)
            .map(<[i16]>::len);
        assert!(silence.all(|run| run < 32), "dropout in selected audio");
        // The finite capture window leaks a little energy into the other tone bin.
        assert!(forbidden_880 < selected_440 * 0.01);

        sources.0[0].kill().unwrap();
        sources.0[0].wait().unwrap();
        let lost = collect(&chunks, Duration::from_millis(600));
        let missing = wait_status(&statuses, Duration::from_secs(2), |status| {
            status
                .unavailable_applications
                .contains(&"org.test.tone-a".into())
        })
        .unwrap();
        assert!(missing.warning.is_some());
        assert!(tone_energy(&lost, 440.0) < selected_440 * 0.1);
        assert!(tone_energy(&lost, 880.0) < 100.0);

        sources
            .0
            .push(start_source("org.test.tone-a", "ToneA", &tone_a));
        let active = wait_status(&statuses, Duration::from_secs(3), |status| {
            status
                .active_applications
                .contains(&"org.test.tone-a".into())
        })
        .unwrap();
        assert!(active.unavailable_applications.is_empty());
        while chunks.try_recv().is_ok() {}
        let restarted = collect(&chunks, Duration::from_secs(2));
        let restarted_440 = tone_energy(&restarted, 440.0);
        let restarted_880 = tone_energy(&restarted, 880.0);
        assert!(restarted_440 > selected_440 * 0.25);
        assert!(restarted_880 < restarted_440 * 0.01);
        drop(capture);
    }

    struct TestDir(std::path::PathBuf);

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct TestChildren(Vec<std::process::Child>);

    impl Drop for TestChildren {
        fn drop(&mut self) {
            for child in &mut self.0 {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn write_tone(path: &std::path::Path, frequency: f64) {
        let mut file = File::create(path).unwrap();
        let mut bytes = Vec::with_capacity(RATE as usize * 30 * 4);
        for sample in 0..RATE as usize * 30 {
            let value = (i16::MAX as f64
                * 0.25
                * (std::f64::consts::TAU * frequency * sample as f64 / f64::from(RATE)).sin())
                as i16;
            bytes.extend_from_slice(&value.to_le_bytes());
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        file.write_all(&bytes).unwrap();
    }

    fn start_source(id: &str, name: &str, path: &std::path::Path) -> std::process::Child {
        Command::new("pw-cat")
            .args([
                "-p",
                "--raw",
                "--rate=48000",
                "--channels=2",
                "--target=0",
                "-n",
                "1440000",
                "-P",
            ])
            .arg(format!("application.id={id} application.name={name}"))
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn collect(chunks: &Receiver<PcmChunk>, duration: Duration) -> Vec<i16> {
        let deadline = Instant::now() + duration;
        let mut samples = Vec::new();
        while Instant::now() < deadline {
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(100));
            if let Ok(chunk) = chunks.recv_timeout(wait) {
                samples.extend(chunk.samples);
            }
        }
        samples
    }

    fn wait_status(
        statuses: &Receiver<SourceStatus>,
        timeout: Duration,
        matches: impl Fn(&SourceStatus) -> bool,
    ) -> Option<SourceStatus> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(status) = statuses.recv_timeout(Duration::from_millis(100))
                && matches(&status)
            {
                return Some(status);
            }
        }
        None
    }

    fn tone_energy(samples: &[i16], frequency: f64) -> f64 {
        let frames = samples.len() / 2;
        if frames == 0 {
            return 0.0;
        }
        let mut real = 0.0;
        let mut imaginary = 0.0;
        let mut window_sum = 0.0;
        for frame in 0..frames {
            let sample = (f64::from(samples[frame * 2]) + f64::from(samples[frame * 2 + 1])) * 0.5;
            let phase = std::f64::consts::TAU * frequency * frame as f64 / f64::from(RATE);
            let window =
                0.5 - 0.5 * (std::f64::consts::TAU * frame as f64 / (frames - 1) as f64).cos();
            real += sample * window * phase.cos();
            imaginary -= sample * window * phase.sin();
            window_sum += window;
        }
        2.0 * real.hypot(imaginary) / window_sum
    }
}
