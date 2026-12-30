//! Reads longer than the block a following reader was prepared for.

use crate::support::{RATE, mono, target, write_for};
use tutti_audio_queue::{FollowReader, FollowReadings, ReadError, Writer, queue};
use tutti_buffers::{ChannelCount, ChannelMap, PlanesBuf};
use tutti_units::{Frame, Samples};

/// The frames a writer pushes at once, unless a test says otherwise.
const WRITE: usize = 256;

/// A following reader prepared for reads of 256, and a writer on the same clock.
struct Bench {
    reader: FollowReader<f32>,
    writer: Writer<f32>,
    readings: FollowReadings,
    read: usize,
    written: usize,
    /// Whether the input of a read's own time arrives only after it.
    lags: bool,
    /// The frames the writer pushes at once.
    write: usize,
    /// How much faster than the reader the writer's clock runs.
    drift: f64,
}

impl Bench {
    fn new(longest_write: usize, capacity: usize, lags: bool) -> Self {
        let (writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(capacity), RATE)
            .expect("the queue is made");
        let mut end = end.follow(Samples::new(longest_write));
        let readings = end.readings();
        let reader = end
            .prepare(RATE, Samples::new(256))
            .expect("the reader is made");
        Self {
            reader,
            writer,
            readings,
            read: 0,
            written: 0,
            lags,
            write: WRITE,
            drift: 0.0,
        }
    }

    /// One read of `frames` frames of a writer of a level of 0.5; which frames came out silent.
    fn read(&mut self, frames: usize) -> (Vec<bool>, Result<(), ReadError>) {
        let due = self.read + if self.lags { 0 } else { frames };
        let due = (due as f64 * (1.0 + self.drift)) as usize;
        let wanted = if self.lags {
            due.saturating_sub(self.write - 1)
        } else {
            due
        };
        while self.written < wanted {
            self.writer
                .push(mono(&vec![0.5_f32; self.write]))
                .expect("there is room");
            self.written += self.write;
        }
        let mut out = PlanesBuf::<f32>::zero(ChannelCount::MONO, Samples::new(frames));
        let result = {
            let mut planes = out.as_planes_mut();
            let at = Frame::new(self.read as u64);
            assert_no_alloc::assert_no_alloc(|| self.reader.read(at, &mut planes))
        };
        self.read += frames;
        let silent = out.as_planes().plane(0).iter().map(|x| x.abs() < 0.25);
        (silent.collect(), result)
    }

    /// Reads of `frames` for twenty seconds: the silent frames of the first read and of all of them,
    /// and of the second half.
    fn run(&mut self, frames: usize) -> (usize, usize, usize) {
        let reads = 48_000 * 20 / frames;
        let (mut first, mut all, mut late) = (0, 0, 0);
        for read in 0..reads {
            let (silent, result) = self.read(frames);
            result.expect("the queue holds enough");
            let count = silent.iter().filter(|&&s| s).count();
            if read == 0 {
                first = count;
            }
            all += count;
            if read >= reads / 2 {
                late += count;
            }
        }
        (first, all, late)
    }
}

/// A read longer than any before refills the queue to the new target once, also with its own input
/// queued: the silence is counted, and nothing lacks after.
#[test]
fn a_longer_read_refills_the_queue_once() {
    for long in [1024, 4096] {
        for short in [0, 600] {
            let mut bench = Bench::new(WRITE, 1 << 16, false);
            for _ in 0..short {
                bench.read(256).1.expect("served");
            }
            let (first, all, late) = bench.run(long);
            assert_eq!(late, 0, "{long} after {short}");
            // The resampler's delay is silent after a start too.
            let most = target(long, WRITE).next_multiple_of(long) + 31;
            assert!(
                first > 0 && all <= most,
                "{long} after {short}: {all} silent"
            );
            if short > 0 {
                let lost = bench.readings.losses().get();
                assert!(
                    lost > 0 && lost + 31 >= all,
                    "{long}: {lost} counted of {all}"
                );
            }
        }
    }
}

/// With the input of each read's own time not queued yet, the queue fills once to the raised
/// target and then keeps up.
#[test]
fn a_longer_read_with_its_input_late_fills_once_and_then_keeps_up() {
    for long in [1024, 4096] {
        let mut bench = Bench::new(WRITE, 1 << 16, true);
        for _ in 0..600 {
            bench.read(256).1.expect("served");
        }
        let (_, all, late) = bench.run(long);
        assert_eq!(late, 0, "{long}");
        let filled = target(long, WRITE);
        assert!(all > 0 && all <= filled + 63, "{long}: {all} silent");
        assert!(
            bench.readings.lead() > Samples::new(long),
            "the target was not raised"
        );
    }
}

/// Reads longer than prepared whose lengths no write divides, at either drift: the target is made
/// again for the longer read, so nothing lacks after the first fill.
#[test]
fn a_longer_read_keeps_the_room_for_a_write() {
    for long in [1000, 1024, 1100, 2000, 3000, 4096] {
        for write in [256, 480] {
            for drift in [-2e-4, 0.0, 2e-4] {
                let mut bench = Bench::new(write, 1 << 16, true);
                bench.write = write;
                bench.drift = drift;
                for _ in 0..600 {
                    bench.read(256).1.expect("served");
                }
                let (_, all, late) = bench.run(long);
                let which = format!("reads of {long}, writes of {write}, drift {drift}");
                assert_eq!(late, 0, "{which}");
                // The first fill: the new target, and the delay.
                assert!(all <= target(long, write) + 63, "{which}: {all} silent");
            }
        }
    }
}

/// A read the queue cannot serve is refused and silent, takes nothing, and the next read plays.
#[test]
fn a_read_the_queue_is_too_small_for_takes_nothing() {
    let mut bench = Bench::new(WRITE, 2048, false);
    for _ in 0..100 {
        bench.read(256).1.expect("served");
    }
    let lead = bench.readings.lead();
    let free = bench.writer.remaining_capacity();
    let mut out = PlanesBuf::<f32>::zero(ChannelCount::MONO, Samples::new(4096));
    out.as_planes_mut().plane_mut(0).fill(1.0);
    let refused = bench
        .reader
        .read(Frame::new(bench.read as u64), &mut out.as_planes_mut());
    assert!(
        matches!(refused, Err(ReadError::TooLong { .. })),
        "{refused:?}"
    );
    assert_eq!(out.as_planes().plane(0), [0.0; 4096]);
    assert_eq!(bench.writer.remaining_capacity(), free);
    assert_eq!(bench.readings.lead(), lead, "the target stays");
    let (silent, result) = bench.read(256);
    result.expect("served");
    assert!(silent.iter().all(|&s| !s));
}

#[test]
fn a_read_of_another_width_is_refused_by_either_reader() {
    let mut bench = Bench::new(WRITE, 4096, false);
    let mut stereo = PlanesBuf::<f32>::zero(ChannelCount::STEREO, Samples::new(64));
    let width = Err(ReadError::Width {
        queue: ChannelCount::MONO,
        given: ChannelCount::STEREO,
    });
    assert_eq!(
        bench
            .reader
            .read(Frame::new(0), &mut stereo.as_planes_mut()),
        width
    );
    let (mut writer, end) =
        queue::<f32>(ChannelMap::MONO, Samples::new(64), RATE).expect("the queue is made");
    writer.push(mono(&[1.0; 8])).expect("there is room");
    let mut reader = end.exact().prepare(RATE).expect("the reader is made");
    assert_eq!(
        reader.read(Frame::new(0), &mut stereo.as_planes_mut()),
        width
    );
    assert_eq!(
        writer.remaining_capacity(),
        Samples::new(56),
        "nothing was taken"
    );
    assert_eq!(writer.losses(), Samples::ZERO);
}

/// A read made in pieces whose queue runs dry in one of them counts every frame it could not give,
/// those of the pieces after it too.
#[test]
fn a_read_in_pieces_that_runs_dry_counts_all_it_lacked() {
    let (mut writer, end) =
        queue::<f32>(ChannelMap::MONO, Samples::new(4096), RATE).expect("the queue is made");
    // A target of 1600 for reads of 384: the longer read raises it to that.
    let mut end = end.follow(write_for(1600, 384));
    let readings = end.readings();
    let mut reader = end
        .prepare(RATE, Samples::new(64))
        .expect("the reader is made");
    let mut read = |frames: usize| {
        let mut out = PlanesBuf::<f32>::zero(ChannelCount::MONO, Samples::new(frames));
        reader
            .read(Frame::new(0), &mut out.as_planes_mut())
            .expect("served");
    };
    read(384);
    writer.push(mono(&[0.5_f32; 1601])).expect("there is room");
    // The start takes 385 frames and leaves 1216; three reads more leave 64.
    for _ in 0..4 {
        read(384);
    }
    assert_eq!(readings.losses(), Samples::ZERO);
    // One piece is served, and the five after it have nothing.
    read(384);
    assert_eq!(readings.losses(), Samples::new(320));
    assert_eq!(writer.losses(), Samples::new(320));
}
