//! A following reader's target against the lengths it is read in and the sizes it is written in.

use crate::support::{RATE, mono};
use tutti_audio_queue::{FollowReader, FollowReadings, OUTPUT_DELAY, ReadError, Writer, queue};
use tutti_buffers::{ChannelCount, ChannelMap, PlanesBuf};
use tutti_units::{Frame, Samples};

/// A following reader prepared for reads of 64 unless said otherwise, and a writer on the same clock that pushes only
/// what fits, a fixed number of frames at once.
struct Stream {
    reader: FollowReader<f32>,
    writer: Writer<f32>,
    readings: FollowReadings,
    /// The frames read, and how many the writer's clock has made.
    time: usize,
    written: usize,
    write: usize,
}

impl Stream {
    fn new(target: usize, capacity: usize, write: usize) -> Self {
        Self::prepared(64, target, capacity, write)
    }

    /// The same for a reader prepared for reads of `block`.
    fn prepared(block: usize, target: usize, capacity: usize, write: usize) -> Self {
        let (writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(capacity), RATE)
            .expect("the queue is made");
        let mut end = end.follow(Samples::new(target));
        let readings = end.readings();
        let reader = end
            .prepare(RATE, Samples::new(block))
            .expect("the reader is made");
        Self {
            reader,
            writer,
            readings,
            time: 0,
            written: 0,
            write,
        }
    }

    /// Pushes `frames` frames of a level of 0.5, if they fit.
    fn push(&mut self, frames: usize) -> bool {
        self.writer.push(mono(&vec![0.5_f32; frames])).is_ok()
    }

    /// One read of `frames` frames, with the input up to its end written as far as it fits; the
    /// number of its frames that came out silent.
    fn read(&mut self, frames: usize) -> Result<usize, ReadError> {
        while self.written < self.time + frames && self.push(self.write) {
            self.written += self.write;
        }
        let mut out = PlanesBuf::<f32>::zero(ChannelCount::MONO, Samples::new(frames));
        {
            let mut planes = out.as_planes_mut();
            let at = Frame::new(self.time as u64);
            assert_no_alloc::assert_no_alloc(|| self.reader.read(at, &mut planes))?;
        }
        self.time += frames;
        let plane = out.as_planes();
        Ok(plane.plane(0).iter().filter(|x| x.abs() < 0.25).count())
    }

    /// Reads of `frames` for `seconds`; the silent frames.
    fn run(&mut self, frames: usize, seconds: usize) -> usize {
        (0..48_000 * seconds / frames)
            .map(|_| self.read(frames).expect("the queue holds the read"))
            .sum()
    }
}

/// Reads that grow by a frame a second, all within what the target covers: not one gap.
#[test]
fn reads_that_grow_within_the_target_bring_no_silence() {
    for write in [64, 480] {
        let mut stream = Stream::new(1024, 1 << 16, write);
        stream.run(64, 2);
        for longer in 65..=123 {
            assert_eq!(
                stream.run(longer, 1),
                0,
                "reads of {longer}, writes of {write}"
            );
        }
    }
}

/// A read longer than any before, with its input queued, raises the target without a gap, and the
/// loop keeps the queue at the new depth: none later either.
#[test]
fn a_target_that_rises_brings_no_silence() {
    let mut stream = Stream::new(300, 1 << 16, 64);
    stream.run(64, 3);
    let lead = stream.readings.lead();
    assert_eq!(stream.run(1000, 30), 0);
    assert!(stream.readings.lead() > lead + Samples::new(700));
}

/// Reads that fit the queue beside a write are served and heard, however near its size: a start
/// never waits for more than the queue can have while the writer goes on.
#[test]
fn long_reads_of_a_small_queue_are_heard() {
    for long in [674, 800, 989, 1000, 1500] {
        let mut stream = Stream::new(1024, 2048, 480);
        stream.run(64, 2);
        stream.run(long, 5);
        assert_eq!(stream.run(long, 5), 0, "reads of {long}");
    }
}

/// A writer that pushes only what fits, under a target it can therefore never reach, is heard.
#[test]
fn a_target_the_writer_cannot_reach_is_started_without() {
    let mut stream = Stream::new(1900, 2048, 480);
    stream.run(64, 2);
    assert_eq!(stream.run(64, 5), 0);
}

/// The queue filled at once before playing, and again after it ran dry, is not what the writer goes
/// on to push: the target stays, and a long read is served.
#[test]
fn a_queue_filled_at_once_does_not_raise_the_target() {
    let mut stream = Stream::new(512, 4096, 64);
    for fill in 0..2 {
        assert!(stream.push(4096), "fill {fill}");
        // The writer says no more until the queue has run out.
        stream.written = stream.time + 8192;
        for _ in 0..80 {
            stream.read(64).expect("served");
        }
        assert!(stream.readings.losses() > Samples::ZERO);
        stream.written = stream.time;
        stream.run(64, 3);
        let kept = stream.readings.lead();
        assert!(kept <= Samples::new(512) + OUTPUT_DELAY, "{fill}: {kept:?}");
        stream.written = stream.time + 8192;
        for _ in 0..80 {
            stream.read(64).expect("served");
        }
    }
    stream.written = stream.time;
    stream.run(2000, 2);
}

/// A read is refused only where the queue cannot hold it, whatever the writer pushes.
#[test]
fn only_a_read_the_queue_cannot_hold_is_too_long() {
    let mut stream = Stream::new(512, 2048, 64);
    assert!(stream.push(2048));
    stream.written = 1 << 30;
    // The resampler's delay is silent.
    assert_eq!(stream.read(2040), Ok(OUTPUT_DELAY.get()));
    assert!(matches!(stream.read(2048), Err(ReadError::TooLong { .. })));
}

/// A push that finds no room says that the queue can get no fuller before it is read: a reader that
/// waits for more starts with what there is.
#[test]
fn a_push_that_does_not_fit_starts_the_reader() {
    let mut stream = Stream::new(1900, 2048, 64);
    stream.written = 1 << 30;
    assert!(stream.push(500));
    assert_eq!(stream.read(64), Ok(64), "under the target");
    assert!(!stream.push(1600));
    assert_eq!(stream.read(64), Ok(OUTPUT_DELAY.get()));
}

/// A writer that cannot wait, as a sound card cannot, drops what does not fit. Where the queue has
/// too little room above the read and the write for the fill the reader is after, the reader asks
/// for less until the writer is no longer refused.
#[test]
fn a_writer_that_is_refused_brings_the_set_point_down() {
    for (read, write) in [(1500, 480), (900, 1024)] {
        for phase in [0, 137] {
            let mut stream = Stream::new(1024, 2048, write);
            // The frames the writer dropped, and the silent ones, from 20 s on.
            let (mut dropped, mut silent) = (0, 0);
            while stream.time < 48_000 * 60 {
                let late = stream.time >= 48_000 * 20;
                while stream.written < stream.time + read + phase {
                    if !stream.push(write) && late {
                        dropped += write;
                    }
                    stream.written += write;
                }
                let gap = stream.read(read).expect("the queue holds the read");
                silent += if late { gap } else { 0 };
            }
            assert_eq!(
                (dropped, silent),
                (0, 0),
                "reads of {read}, writes of {write}, {phase} ahead"
            );
        }
    }
}

/// The same once there is a set point: a writer that starts to write more at once than the queue
/// has room for above it drops frames until the set point has come down, and none after.
#[test]
fn a_set_point_the_writer_no_longer_fits_over_comes_down() {
    let mut stream = Stream::new(1900, 2048, 64);
    stream.run(64, 3);
    let lead = stream.readings.lead();
    let mut dropped = 0;
    let from = stream.time;
    while stream.time < from + 48_000 * 60 {
        while stream.written < stream.time + 64 {
            if !stream.push(480) && stream.time >= from + 48_000 * 20 {
                dropped += 480;
            }
            stream.written += 480;
        }
        assert_eq!(stream.read(64), Ok(0));
    }
    assert_eq!(dropped, 0);
    assert!(stream.readings.lead() + Samples::new(64) < lead);
}

/// A reader that stops for a second while a writer that cannot wait goes on: the writer is refused
/// all that second. Once the reader is back the set point is where it was, and the next late write
/// is no gap.
#[test]
fn a_reader_that_stalls_keeps_its_set_point() {
    for (capacity, write) in [(2048, 64), (2048, 480), (8192, 480)] {
        let mut stream = Stream::new(1024, capacity, write);
        stream.run(64, 5);
        let lead = stream.readings.lead();
        for _ in 0..48_000 / write {
            let _ = stream.push(write);
            stream.written += write;
        }
        stream.time = stream.written;
        stream.run(64, 60);
        let after = stream.readings.lead();
        // The writer is late by half of what the queue has at its lowest.
        stream.written += 256;
        let silent = stream.run(64, 5);
        assert_eq!(silent, 0, "{capacity}, writes of {write}: lead {after:?}");
        assert!(
            after + Samples::new(64) >= lead,
            "{capacity}: {lead:?} -> {after:?}"
        );
    }
}

/// For reads of the length prepared for, a target that covers the read's input, the burst between
/// two reads and a second of drift, in a queue with room for a burst above it: no gap, and no push
/// refused.
#[test]
fn a_target_that_covers_read_burst_and_drift_has_no_gap() {
    for read in [64_usize, 512, 900, 1500] {
        for write in [256, 480, 1024, 4096] {
            // The input of the read is its frames, 0.1% and two more.
            let target = read + read.div_ceil(1000) + 2 + write + 48;
            // The writer pushes all that is due before a read, in pushes of `write`.
            let burst = read.div_ceil(write) * write;
            // A burst above the target, and a little for what the resampler takes ahead.
            let mut stream = Stream::prepared(read, target, target + burst + 64, write);
            let mut silent = 0;
            while stream.time < 48_000 * 10 {
                while stream.written < stream.time + read {
                    assert!(stream.push(write), "reads of {read}, writes of {write}");
                    stream.written += write;
                }
                let gap = stream.read(read).expect("the queue holds the read");
                silent += if stream.time > 48_000 { gap } else { 0 };
            }
            assert_eq!(silent, 0, "reads of {read}, writes of {write}");
        }
    }
}
