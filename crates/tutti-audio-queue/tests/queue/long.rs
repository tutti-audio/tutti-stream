//! Reads longer than the block a following reader was prepared for.

use crate::support::{RATE, mono};
use tutti_audio_queue::{FollowReader, FollowReadings, ReadError, Writer, queue};
use tutti_buffers::{ChannelCount, ChannelMap, PlanesBuf};
use tutti_units::{Frame, Samples};

/// The frames a writer pushes at once.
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
}

impl Bench {
    fn new(target: usize, capacity: usize, lags: bool) -> Self {
        let (writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(capacity), RATE);
        let mut end = end.follow(Samples::new(target));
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
        }
    }

    /// One read of `frames` frames of a writer of a level of 0.5; which frames came out silent.
    fn read(&mut self, frames: usize) -> (Vec<bool>, Result<(), ReadError>) {
        let due = self.read + if self.lags { 0 } else { frames };
        let wanted = if self.lags {
            due.saturating_sub(WRITE - 1)
        } else {
            due
        };
        while self.written < wanted {
            let _ = self.writer.push(mono(&[0.5_f32; WRITE]));
            self.written += WRITE;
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

    /// Reads of `frames` for six seconds: the silent frames of the first read and of all of them,
    /// and of the second half.
    fn run(&mut self, frames: usize) -> (usize, usize, usize) {
        let reads = 48_000 * 6 / frames;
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

/// With the input already queued, a read longer than any before, of a queue that was playing,
/// costs the resampler's delay once and nothing after, though the reader was prepared for a quarter
/// of it or less.
#[test]
fn a_longer_read_with_its_input_queued_is_silent_for_the_delay_only() {
    for long in [1024, 4096] {
        for short in [0, 600] {
            let mut bench = Bench::new(512, 1 << 16, false);
            for _ in 0..short {
                bench.read(256).1.expect("served");
            }
            let (_, all, late) = bench.run(long);
            assert_eq!(late, 0, "{long} after {short}");
            // With nothing read before, the first read also finds the queue under its target.
            let start = if short == 0 { long } else { 0 };
            assert!(all <= start + 31, "{long} after {short}: {all} silent");
        }
    }
}

/// With the input of each read's own time not queued yet, the queue fills once to the raised
/// target and then keeps up.
#[test]
fn a_longer_read_with_its_input_late_fills_once_and_then_keeps_up() {
    for long in [1024, 4096] {
        let mut bench = Bench::new(512, 1 << 16, true);
        for _ in 0..600 {
            bench.read(256).1.expect("served");
        }
        let (_, all, late) = bench.run(long);
        assert_eq!(late, 0, "{long}");
        assert!(all > 0 && all <= long + 63, "{long}: {all} silent");
        assert!(
            bench.readings.lead() > Samples::new(long),
            "the target was not raised"
        );
    }
}

/// A read the queue cannot serve is refused and silent, takes nothing, and the next read plays.
#[test]
fn a_read_the_queue_is_too_small_for_takes_nothing() {
    let mut bench = Bench::new(512, 2048, false);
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
    let mut bench = Bench::new(512, 4096, false);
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
    let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(64), RATE);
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
    let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(4096), RATE);
    let mut end = end.follow(Samples::new(512));
    let readings = end.readings();
    let mut reader = end
        .prepare(RATE, Samples::new(64))
        .expect("the reader is made");
    writer.push(mono(&[0.5_f32; 513])).expect("there is room");
    let mut read = |frames: usize| {
        let mut out = PlanesBuf::<f32>::zero(ChannelCount::MONO, Samples::new(frames));
        reader
            .read(Frame::new(0), &mut out.as_planes_mut())
            .expect("served");
    };
    // The start takes 65 frames and leaves 448; the next read leaves 64.
    read(64);
    read(384);
    assert_eq!(readings.losses(), Samples::ZERO);
    // One piece is served, and the five after it have nothing.
    read(384);
    assert_eq!(readings.losses(), Samples::new(320));
    assert_eq!(writer.losses(), Samples::new(320));
}
