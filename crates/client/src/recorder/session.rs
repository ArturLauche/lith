//! Continuous recording: finished replay segments are copied beside the clips and joined on stop.

use super::{Shared, completed_segments, export_segments};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const PREFIX: &str = ".lith-recording-";
const INDEX: &str = "index.csv";
const TRACKS: &str = "tracks.txt";
/// Copy often enough that pruning, which keeps at least two spare segments, never wins.
const POLL: Duration = Duration::from_millis(500);
/// Stop recording before the clip folder's disk is full. Joining needs a second copy.
const MIN_FREE: u64 = 512 * 1024 * 1024;

pub struct Recording {
    pub started: Instant,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<io::Result<Vec<PathBuf>>>>,
}

impl Recording {
    pub(super) fn start(
        buffer: PathBuf,
        output: PathBuf,
        prefix: String,
        shared: Shared,
    ) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::Builder::new()
            .name("lith-recording".into())
            .spawn(move || collect(&buffer, &output, &prefix, &shared, &stopping))?;
        Ok(Self {
            started: Instant::now(),
            stop,
            worker: Some(worker),
        })
    }

    /// Ask the recording to end after the segment being written now.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Wait for the clips. A capture size change splits a recording into several.
    pub fn finish(mut self) -> io::Result<Vec<PathBuf>> {
        self.request_stop();
        self.worker.take().map_or_else(
            || Ok(Vec::new()),
            |worker| match worker.join() {
                Ok(result) => result,
                Err(_) => Err(io::Error::other("Recording stopped unexpectedly")),
            },
        )
    }
}

fn collect(
    buffer: &Path,
    output: &Path,
    prefix: &str,
    shared: &Shared,
    stop: &AtomicBool,
) -> io::Result<Vec<PathBuf>> {
    // Segments finished before the start are replay, not recording.
    let mut last = {
        let _lock = shared.gate.lock().unwrap();
        newest(&completed_segments(buffer, usize::MAX)?.1)
    };
    let mut series = None;
    let mut folder: Option<PathBuf> = None;
    let mut folders = Vec::new();
    let mut deadline = None;
    loop {
        // Read before copying, so the final segments of a stopped recorder are still collected.
        let ended = shared.done.load(Ordering::Relaxed);
        let (current, segments) = {
            let _lock = shared.gate.lock().unwrap();
            // Keep what was copied if the buffer disappears.
            let Ok((current, segments)) = completed_segments(buffer, usize::MAX) else {
                break;
            };
            // Open files stay readable after pruning.
            let segments = segments
                .into_iter()
                .filter(|(path, _)| Some(path) > last.as_ref())
                .map(|(path, duration)| Ok((File::open(&path)?, path, duration)))
                .collect::<io::Result<Vec<_>>>()?;
            (current, segments)
        };
        let copied = !segments.is_empty();
        for (mut source, path, duration) in segments {
            if series != Some(current) || folder.is_none() {
                series = Some(current);
                let tracks = shared
                    .report
                    .lock()
                    .unwrap()
                    .audio_tracks
                    .get(&current)
                    .cloned();
                let next = create_folder(output, &tracks.unwrap_or_default())?;
                folders.push(next.clone());
                folder = Some(next);
            }
            if let (Some(folder), Some(name)) = (&folder, path.file_name()) {
                let mut target = File::create_new(folder.join(name))?;
                io::copy(&mut source, &mut target)?;
                // Listed only once complete, so recovery never sees a partial segment.
                writeln!(
                    OpenOptions::new()
                        .append(true)
                        .create(true)
                        .open(folder.join(INDEX))?,
                    "{},{duration:.6}",
                    name.to_string_lossy()
                )?;
            }
            last = Some(path);
        }
        let full = crate::platform::free_space(output).is_some_and(|free| free < MIN_FREE);
        if full {
            *shared.warning.lock().unwrap() =
                Some("Recording stopped: the clip folder is almost full.".into());
        }
        if ended || full {
            break;
        }
        if stop.load(Ordering::Relaxed) {
            // The first segment to finish after the request is the one that covers it.
            let now = Instant::now();
            match deadline {
                None => deadline = Some(now + Duration::from_secs(5)),
                Some(deadline) if copied || now >= deadline => break,
                Some(_) => {}
            }
        }
        thread::sleep(POLL);
    }
    let mut clips = Vec::new();
    for folder in folders {
        clips.push(join(&folder, output, prefix)?);
    }
    if clips.is_empty() {
        return Err(io::Error::other("Nothing was recorded"));
    }
    Ok(clips)
}

fn newest(segments: &[(PathBuf, f64)]) -> Option<PathBuf> {
    segments.last().map(|(path, _)| path.clone())
}

fn create_folder(output: &Path, tracks: &[String]) -> io::Result<PathBuf> {
    for nonce in 0..1000 {
        let folder = output.join(format!("{PREFIX}{}-{nonce}", std::process::id()));
        match crate::platform::private_dir_builder().create(&folder) {
            Ok(()) => {
                fs::write(folder.join(TRACKS), tracks.join("\n"))?;
                return Ok(folder);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("Could not create a recording folder"))
}

/// Join a recording folder into a clip. The folder is removed only after the clip is published.
fn join(folder: &Path, output: &Path, prefix: &str) -> io::Result<PathBuf> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid recording index");
    let segments = fs::read_to_string(folder.join(INDEX))?
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| {
            let (name, duration) = line.trim_end().split_once(',').ok_or_else(invalid)?;
            if !super::is_segment_name(name) {
                return Err(invalid());
            }
            let duration = duration.parse::<f64>().map_err(|_| invalid())?;
            Ok((folder.join(name), duration))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let tracks = fs::read_to_string(folder.join(TRACKS))?
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let clip = export_segments(folder, &segments, output, prefix, &tracks)?;
    let _ = fs::remove_dir_all(folder);
    Ok(clip)
}

/// Join recordings left in the clip folder by a Lith process that no longer runs.
pub fn recover(output: &Path, prefix: &str) -> Vec<Result<PathBuf, String>> {
    let Ok(entries) = fs::read_dir(output) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .strip_prefix(PREFIX)
                .and_then(|name| name.split('-').next()?.parse().ok())
                .is_some_and(|pid| !super::process_may_be_alive(pid))
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry.path().join(INDEX).exists()
        })
        .map(|entry| {
            join(&entry.path(), output, prefix)
                .map_err(|error| format!("{}: {error}", entry.path().display()))
        })
        .collect()
}
