use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

#[cfg(windows)]
pub mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub pixel: &'static str,
}

pub enum FrameMessage {
    Format(Format),
    Frame(Instant, Vec<u8>),
    Stop,
}

/// The few frame slots between a capture callback and the recorder.
pub struct FrameGate {
    slots: usize,
    waiting: AtomicUsize,
    dropped: AtomicU64,
}

impl FrameGate {
    /// FFmpeg makes video wait for sound, which reaches it 120 ms later, so 200 ms of frames may
    /// queue. Each is a whole uncompressed picture, so the number must stay small.
    pub fn new(fps: u32) -> Self {
        Self {
            slots: (fps as usize / 5).max(2),
            waiting: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    /// A channel for these frames that always has room for a few other messages.
    pub fn channel(&self) -> (SyncSender<FrameMessage>, Receiver<FrameMessage>) {
        mpsc::sync_channel(self.slots + 7)
    }

    /// Reserve a slot, or count a dropped frame when the recorder is too far behind.
    pub fn claim(&self) -> bool {
        // Only the capture callback adds, so nothing can take the slot in between.
        let free = self.waiting.load(Ordering::Relaxed) < self.slots;
        if free {
            self.waiting.fetch_add(1, Ordering::Relaxed);
        } else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        free
    }

    pub fn release(&self) {
        self.waiting.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// Thins a capture source to the target rate on a fixed grid.
pub struct Pacer {
    interval: Duration,
    due: Option<Instant>,
}

impl Pacer {
    pub fn new(fps: u32) -> Self {
        Self {
            interval: Duration::from_secs_f64(1.0 / f64::from(fps)),
            due: None,
        }
    }

    /// Compositor jitter delivers frames slightly early, so accept them a quarter interval ahead.
    pub fn accepts(&self, time: Instant) -> bool {
        self.due.is_none_or(|due| time + self.interval / 4 >= due)
    }

    pub fn advance(&mut self, time: Instant) {
        let due = self.due.unwrap_or(time);
        self.due = Some(if time.saturating_duration_since(due) >= self.interval {
            time + self.interval
        } else {
            due + self.interval
        });
    }
}

pub fn packed_frame(
    bytes: &[u8],
    offset: usize,
    size: usize,
    stride: i32,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    let row = (width as usize).checked_mul(4)?;
    let pitch = if stride == 0 {
        row
    } else {
        stride.unsigned_abs() as usize
    };
    if pitch < row
        || height == 0
        || (height as usize - 1).checked_mul(pitch)?.checked_add(row)? > size
    {
        return None;
    }
    let distance = (height as usize - 1).checked_mul(pitch)?;
    let last = if stride < 0 {
        offset.checked_sub(distance)?
    } else {
        offset.checked_add(distance)?
    };
    if offset.max(last).checked_add(row)? > bytes.len() {
        return None;
    }
    let mut out = vec![0; row.checked_mul(height as usize)?];
    for y in 0..height as usize {
        let start = if stride < 0 {
            offset.checked_sub(y.checked_mul(pitch)?)?
        } else {
            offset.checked_add(y.checked_mul(pitch)?)?
        };
        if start.checked_add(row)? > bytes.len() {
            return None;
        }
        out[y * row..(y + 1) * row].copy_from_slice(&bytes[start..start + row]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepted(source: f64, fps: u32) -> usize {
        let origin = Instant::now();
        let mut pacer = Pacer::new(fps);
        (0..(source * 10.0) as u32)
            .filter(|&i| {
                // Deterministic +-1 ms jitter.
                let jitter = f64::from(i.wrapping_mul(2_654_435_761) >> 16) / 65_536.0 * 0.002;
                let time = origin + Duration::from_secs_f64(f64::from(i) / source + jitter);
                let accept = pacer.accepts(time);
                if accept {
                    pacer.advance(time);
                }
                accept
            })
            .count()
    }

    #[test]
    fn pacing_keeps_matching_rates_and_thins_faster_sources() {
        assert_eq!(accepted(60.0, 60), 600);
        for (source, fps) in [(144.0, 60), (120.0, 60), (75.0, 60), (60.0, 30)] {
            let frames = accepted(source, fps) as i64;
            let expected = i64::from(fps) * 10;
            assert!(
                (frames - expected).abs() <= 2,
                "{source} -> {fps}: {frames}"
            );
        }
    }

    #[test]
    fn gate_holds_a_few_frames_and_counts_drops() {
        let gate = FrameGate::new(30);
        for _ in 0..6 {
            assert!(gate.claim());
        }
        assert!(!gate.claim());
        gate.release();
        assert!(gate.claim());
        assert!(!gate.claim());
        assert_eq!(gate.dropped(), 2);
    }
}
