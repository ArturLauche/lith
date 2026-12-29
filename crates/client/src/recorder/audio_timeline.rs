use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
#[cfg(any(unix, test))]
use std::time::Duration;
use std::time::Instant;

use super::MicrophoneMuteStatus;

pub(super) struct MicrophoneMute {
    requested: AtomicBool,
    applied: AtomicU8,
    available: AtomicBool,
}

impl MicrophoneMute {
    pub fn new(initially_muted: bool) -> Arc<Self> {
        Arc::new(Self {
            requested: AtomicBool::new(initially_muted),
            applied: AtomicU8::new(0),
            available: AtomicBool::new(false),
        })
    }

    pub fn requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    pub fn apply(&self, block: &mut [u8]) -> bool {
        let mut muted = self.requested();
        if !muted {
            // Withdraw an earlier mute confirmation before live samples can be written, then look
            // again: a request after this point sees "pending" until a silent block is out.
            let _ = self
                .applied
                .compare_exchange(2, 0, Ordering::AcqRel, Ordering::Acquire);
            muted = self.requested();
        }
        if muted {
            block.fill(0);
        }
        muted
    }

    /// Silence samples at capture. Blocks arrive late, so keep silencing shortly after an unmute:
    /// they may still hold sound from before it.
    pub fn capture(&self, block: &mut [u8], quiet_until: &mut Option<Instant>) {
        let now = Instant::now();
        if self.requested() {
            *quiet_until = Some(now + std::time::Duration::from_millis(100));
        }
        if quiet_until.is_some_and(|until| now < until) {
            block.fill(0);
        }
    }

    pub fn acknowledge(&self, muted: bool) {
        self.applied
            .store(if muted { 2 } else { 1 }, Ordering::Release);
    }

    pub fn request(&self, muted: bool) -> Result<(), &'static str> {
        // Keep the choice even while disconnected, so a returning microphone respects it.
        self.requested.store(muted, Ordering::Release);
        if self.available.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err("Microphone input is unavailable; the choice applies if it returns")
        }
    }

    pub fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::Release);
        if !available {
            self.applied.store(0, Ordering::Release);
        }
    }

    pub fn status(&self) -> MicrophoneMuteStatus {
        if !self.available.load(Ordering::Acquire) {
            return MicrophoneMuteStatus::Unavailable;
        }
        let requested = self.requested();
        let applied = match self.applied.load(Ordering::Acquire) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        };
        if applied == Some(requested) {
            MicrophoneMuteStatus::Confirmed(requested)
        } else {
            MicrophoneMuteStatus::Pending(requested)
        }
    }
}

pub(super) struct Packet {
    pub time: Instant,
    pub data: Vec<u8>,
}

/// Largest disagreement between sample count and arrival time that counts as scheduling jitter.
// shortcut: a source clock that drifts from the system clock jumps once per 80 ms of drift, about
// every 25 minutes at 50 ppm; resample if long recordings show it.
#[cfg(unix)]
const MAX_JITTER: Duration = Duration::from_millis(80);

/// Stamps untimed PCM by sample count, so arrival jitter cannot open gaps between blocks.
#[cfg(unix)]
#[derive(Default)]
pub(super) struct SampleClock {
    next: Option<Instant>,
}

#[cfg(unix)]
impl SampleClock {
    /// Start time of a block of `duration` that finished arriving at `arrival`.
    pub fn stamp(&mut self, arrival: Instant, duration: Duration) -> Instant {
        let observed = arrival.checked_sub(duration).unwrap_or(arrival);
        let start = self
            .next
            .filter(|next| {
                next.saturating_duration_since(observed) <= MAX_JITTER
                    && observed.saturating_duration_since(*next) <= MAX_JITTER
            })
            .unwrap_or(observed);
        self.next = Some(start + duration);
        start
    }
}

/// Where a timeline ends, set once the last video frame is known.
pub(super) struct TimelineEnd(std::sync::atomic::AtomicI64);

impl Default for TimelineEnd {
    fn default() -> Self {
        Self(i64::MAX.into())
    }
}

impl TimelineEnd {
    pub fn set(&self, length: std::time::Duration, rate: u32) {
        let position = (length.as_secs_f64() * f64::from(rate)).round() as i64;
        self.0.store(position, Ordering::Release);
    }

    /// Bytes of the next block that belong before the end; zero once the timeline is complete.
    pub fn clip(&self, timeline: &Timeline, block: usize) -> usize {
        let left = self
            .0
            .load(Ordering::Acquire)
            .saturating_sub(timeline.position);
        let frames = (block / timeline.frame_bytes) as i64;
        left.clamp(0, frames) as usize * timeline.frame_bytes
    }
}

pub(super) struct Timeline {
    pub origin: Instant,
    pub rate: u32,
    pub frame_bytes: usize,
    pub position: i64,
    pub pending: VecDeque<Packet>,
}

impl Timeline {
    pub fn render(&mut self, output: &mut [u8]) {
        output.fill(0);
        let end = self.position + (output.len() / self.frame_bytes) as i64;
        while let Some(packet) = self.pending.front() {
            let time = if packet.time >= self.origin {
                packet.time.duration_since(self.origin).as_secs_f64()
            } else {
                -self.origin.duration_since(packet.time).as_secs_f64()
            };
            let start = (time * f64::from(self.rate)).round() as i64;
            if start >= end {
                break;
            }
            let packet_end = start + (packet.data.len() / self.frame_bytes) as i64;
            let from = self.position.max(start);
            let to = end.min(packet_end);
            if from < to {
                let input = (from - start) as usize * self.frame_bytes;
                let output_at = (from - self.position) as usize * self.frame_bytes;
                let len = (to - from) as usize * self.frame_bytes;
                output[output_at..output_at + len]
                    .copy_from_slice(&packet.data[input..input + len]);
            }
            if packet_end > end {
                break;
            }
            self.pending.pop_front();
        }
        self.position = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_mute_waits_for_a_complete_block_before_confirmation() {
        let mute = MicrophoneMute::new(true);
        assert_eq!(mute.status(), MicrophoneMuteStatus::Unavailable);
        mute.set_available(true);
        assert_eq!(mute.status(), MicrophoneMuteStatus::Pending(true));

        let mut captured_while_muted = [42; 4];
        assert!(mute.apply(&mut captured_while_muted));
        assert_eq!(captured_while_muted, [0; 4]);
        mute.acknowledge(true);
        assert_eq!(mute.status(), MicrophoneMuteStatus::Confirmed(true));

        mute.request(false).unwrap();
        assert_eq!(mute.status(), MicrophoneMuteStatus::Pending(false));
        assert!(!mute.apply(&mut captured_while_muted));
        assert_eq!(captured_while_muted, [0; 4]);
        mute.acknowledge(false);
        assert_eq!(mute.status(), MicrophoneMuteStatus::Confirmed(false));
        // Muting while a live block is still being written must not look confirmed.
        mute.request(true).unwrap();
        mute.acknowledge(true);
        mute.request(false).unwrap();
        assert!(!mute.apply(&mut captured_while_muted));
        mute.request(true).unwrap();
        assert_eq!(mute.status(), MicrophoneMuteStatus::Pending(true));
        mute.set_available(false);
        assert_eq!(mute.status(), MicrophoneMuteStatus::Unavailable);
    }

    #[test]
    fn late_blocks_stay_silent_just_after_unmute() {
        let mute = MicrophoneMute::new(true);
        mute.set_available(true);
        let mut quiet = None;
        let mut block = [42; 4];
        mute.capture(&mut block, &mut quiet);
        assert_eq!(block, [0; 4]);
        mute.request(false).unwrap();
        block.fill(42);
        mute.capture(&mut block, &mut quiet);
        assert_eq!(block, [0; 4]);
        std::thread::sleep(Duration::from_millis(110));
        block.fill(42);
        mute.capture(&mut block, &mut quiet);
        assert_eq!(block, [42; 4]);
    }

    #[test]
    fn microphone_samples_captured_while_muted_stay_silent_after_unmute() {
        let mute = MicrophoneMute::new(true);
        mute.set_available(true);
        let origin = Instant::now();
        let mut captured = vec![42; 8];
        mute.apply(&mut captured);
        let mut timeline = Timeline {
            origin,
            rate: 1000,
            frame_bytes: 2,
            position: 0,
            pending: VecDeque::from([Packet {
                time: origin,
                data: captured,
            }]),
        };
        mute.request(false).unwrap();
        let mut output = [0; 8];
        timeline.render(&mut output);
        mute.apply(&mut output);
        assert_eq!(output, [0; 8]);
    }

    #[test]
    fn aligns_packets_and_pads_gaps_without_shifting_audio() {
        let origin = Instant::now();
        let mut timeline = Timeline {
            origin,
            rate: 1000,
            frame_bytes: 2,
            position: 0,
            pending: VecDeque::from([
                Packet {
                    time: origin - Duration::from_millis(1),
                    data: vec![1, 1, 2, 2],
                },
                Packet {
                    time: origin + Duration::from_millis(3),
                    data: vec![3, 3, 4, 4, 5, 5],
                },
            ]),
        };
        let mut block = [0; 8];
        timeline.render(&mut block);
        assert_eq!(block, [2, 2, 0, 0, 0, 0, 3, 3]);
        timeline.render(&mut block);
        assert_eq!(block, [4, 4, 5, 5, 0, 0, 0, 0]);
        assert!(timeline.pending.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn bursty_blocks_render_without_gaps() {
        const RATE: u32 = 48_000;
        const FRAMES: usize = 960;
        let origin = Instant::now();
        let period = Duration::from_millis(20);
        // PipeWire delivers 1024-sample quanta, so 960-sample blocks complete unevenly.
        let mut clock = SampleClock::default();
        let mut pending = VecDeque::new();
        for block in 0..200u32 {
            let quanta = (f64::from(block + 1) * 960.0 / 1024.0).ceil();
            let arrival = origin + Duration::from_secs_f64(quanta * 1024.0 / f64::from(RATE));
            pending.push_back(Packet {
                time: clock.stamp(arrival, period),
                data: vec![1; FRAMES * 2],
            });
        }
        let mut timeline = Timeline {
            origin,
            rate: RATE,
            frame_bytes: 2,
            position: 0,
            pending,
        };
        let mut output = vec![0; FRAMES * 2 * 190];
        timeline.render(&mut output);
        let first = output.iter().position(|&sample| sample == 1).unwrap();
        assert!(output[first..].iter().all(|&sample| sample == 1));

        // A real device gap still re-anchors instead of shifting later audio.
        let mut clock = SampleClock::default();
        clock.stamp(origin + period, period);
        let late = origin + Duration::from_millis(500);
        assert_eq!(clock.stamp(late, period), late - period);
    }
}
