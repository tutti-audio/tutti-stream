//! What a writer tells a following reader of the sizes it pushes, over two gauges.

use tutti_rt_metrics::{Gauge, GaugeWriter, gauge};

/// The pushes the writer remembers, to know the sizes it pushes now.
const RECENT: usize = 8;

/// The writer's side.
///
/// Both numbers are published before the push's frames are, so a reader that sees the frames sees
/// them too.
#[derive(Debug)]
pub(crate) struct PaceWriter {
    /// The frames of the last pushes, refused ones too; zero where there was none yet.
    recent: [u64; RECENT],
    /// Where the next one goes.
    next: usize,
    /// The largest push that counts towards a reader's target.
    largest: u64,
    largest_cell: GaugeWriter<u64>,
    /// The largest of `recent`.
    latest_cell: GaugeWriter<u64>,
}

impl PaceWriter {
    /// A push of `frames` frames is about to be accepted, into an empty queue if `into_empty`.
    ///
    /// A push into an empty queue counts towards the target only as far as two of the last pushes
    /// were as large: a queue filled before playing, or again after it ran dry, is not the size
    /// its writer goes on to push. A writer that always pushes much at once still counts, from its
    /// third such push.
    pub(crate) fn accept(&mut self, frames: u64, into_empty: bool) {
        let counted = if into_empty {
            frames.min(self.second_latest())
        } else {
            frames
        };
        if counted > self.largest {
            self.largest = counted;
            self.largest_cell.set(counted);
        }
        self.remember(frames);
    }

    /// A push of `frames` frames, no more than the queue holds, found no room.
    pub(crate) fn refuse(&mut self, frames: u64) {
        self.remember(frames);
    }

    fn latest(&self) -> u64 {
        self.recent.iter().copied().max().unwrap_or(0)
    }

    /// The second largest of `recent`, which may equal the largest.
    fn second_latest(&self) -> u64 {
        let mut sorted = self.recent;
        sorted.sort_unstable();
        sorted[RECENT - 2]
    }

    fn remember(&mut self, frames: u64) {
        let before = self.latest();
        self.recent[self.next] = frames;
        self.next = (self.next + 1) % RECENT;
        let latest = self.latest();
        if latest != before {
            self.latest_cell.set(latest);
        }
    }
}

/// The reader's side. Clones read the same writer.
#[derive(Clone, Debug)]
pub(crate) struct Pace {
    largest: Gauge<u64>,
    latest: Gauge<u64>,
}

impl Pace {
    /// The largest push that counts towards the target, in frames. It only grows.
    pub(crate) fn largest(&self) -> usize {
        usize::try_from(self.largest.get()).unwrap_or(usize::MAX)
    }

    /// The largest of the writer's last pushes, in frames, refused ones too.
    pub(crate) fn latest(&self) -> usize {
        usize::try_from(self.latest.get()).unwrap_or(usize::MAX)
    }
}

/// Both sides, of a writer that has pushed nothing.
pub(crate) fn pace() -> (PaceWriter, Pace) {
    let (largest_cell, largest) = gauge(0_u64);
    let (latest_cell, latest) = gauge(0_u64);
    let writer = PaceWriter {
        recent: [0; RECENT],
        next: 0,
        largest: 0,
        largest_cell,
        latest_cell,
    };
    (writer, Pace { largest, latest })
}
