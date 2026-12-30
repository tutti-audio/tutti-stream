//! Following readers over a spread of reads, writes, drifts and kinds of writer, each with a
//! queue of exactly the capacity asked for: no gap once a reader plays, and no push that finds no
//! room.

use crate::support::{RATE, mono, target};
use tutti_audio_queue::{OUTPUT_DELAY, following_capacity, queue};
use tutti_buffers::{ChannelCount, ChannelMap, PlanesBuf};
use tutti_units::{Frame, Samples};

/// One setting.
#[derive(Clone, Copy, Debug)]
struct Setting {
    /// The longest read, as `prepare` is told it.
    read: usize,
    /// The longest write, as `follow` is told it.
    write: usize,
    /// The frames of one push: a write is made of them.
    push: usize,
    /// How much faster than the reader the writer's clock runs.
    drift: f64,
    /// Whether the reads are of any length up to `read`.
    uneven: bool,
    /// Whether the writer pushes only what it finds room for.
    looks_first: bool,
    /// Whether the writer has filled the queue before the first read.
    writer_first: bool,
}

/// Runs `setting` for eight seconds: the silent frames of a reader that plays, and the frames the
/// writer found no room for after that.
fn run(setting: Setting) -> (usize, usize) {
    let Setting {
        read,
        write,
        push,
        drift,
        uneven,
        looks_first,
        writer_first,
    } = setting;
    let capacity = following_capacity(RATE, Samples::new(read), Samples::new(write));
    let (mut writer, end) =
        queue::<f32>(ChannelMap::MONO, capacity, RATE).expect("the queue is made");
    let mut reader = end
        .follow(Samples::new(write))
        .prepare(RATE, Samples::new(read))
        .expect("the queue is of the capacity asked for");
    let level = vec![0.5_f32; capacity.get().max(push)];
    if writer_first {
        while writer.push(mono(&level[..push])).is_ok() {}
    }
    let mut out = PlanesBuf::<f32>::zero(ChannelCount::MONO, Samples::new(read));
    let (mut time, mut written, mut seed) = (0, 0, 1_usize);
    let (mut started, mut silent, mut lost) = (false, 0, 0);
    while time < 48_000 * 8 {
        seed = (seed * 75 + 74) % 65_537;
        let frames = if uneven { 1 + seed % read } else { read };
        // The writes the writer's clock has finished by the end of this read.
        let due = ((time + frames) as f64 * (1.0 + drift)) as usize;
        while written + write <= due {
            let mut left = write;
            while left > 0 {
                let now = left.min(push);
                let room = !looks_first || writer.remaining_capacity().get() >= now;
                if !(room && writer.push(mono(&level[..now])).is_ok()) && started {
                    lost += now;
                }
                left -= now;
            }
            written += write;
        }
        let mut planes = out.as_planes_mut();
        let mut planes = planes.slice_mut(0..frames);
        reader
            .read(Frame::new(time as u64), &mut planes)
            .expect("the read is no longer than prepared for");
        let zeros = out.as_planes().plane(0)[..frames]
            .iter()
            .filter(|x| x.abs() < 0.25)
            .count();
        if started {
            silent += zeros;
        }
        // The resampler's delay is silent after a start.
        started |= zeros < frames;
        time += frames;
    }
    assert!(started, "{setting:?}: never heard");
    (silent, lost)
}

#[test]
fn an_accepted_setting_has_no_gap_and_finds_room_for_every_push() {
    let mut failed = Vec::new();
    for read in [64, 512, 1500, 4096] {
        for write in [64, 480, 1024, 4096] {
            for (drift, uneven, writer_first) in [
                (-9.9e-4, false, false),
                (9.9e-4, false, true),
                (-5e-5, true, true),
                (5e-4, true, false),
            ] {
                for (push, looks_first) in [(write, false), (256.min(write), true)] {
                    let setting = Setting {
                        read,
                        write,
                        push,
                        drift,
                        uneven,
                        looks_first,
                        writer_first,
                    };
                    let (silent, lost) = run(setting);
                    // The delay that follows a start is in the first figure.
                    if silent > OUTPUT_DELAY.get() || lost > 0 {
                        failed.push((setting, silent, lost));
                    }
                }
            }
        }
    }
    assert!(failed.is_empty(), "{} fail: {failed:#?}", failed.len());
}

/// The smallest reads and writes have the least to spare: a writer 990 ppm slow is where a reserve
/// of one second of drift runs dry while the steering finds its clock.
#[test]
fn the_reserve_covers_a_slow_writer_of_the_smallest_reads_and_writes() {
    for (read, write) in [(1, 1), (8, 32)] {
        let setting = Setting {
            read,
            write,
            push: write,
            drift: -9.9e-4,
            uneven: false,
            looks_first: false,
            writer_first: false,
        };
        let (silent, lost) = run(setting);
        assert!(
            silent <= OUTPUT_DELAY.get() && lost == 0,
            "{setting:?}: {silent} silent, {lost} lost"
        );
    }
}

/// A read longer than prepared for, in a queue that has room for it, raises the target: a reader
/// that has its input goes on, and nothing lacks after.
#[test]
fn a_longer_read_than_prepared_for_is_served_on_the_same_terms() {
    for (read, long, write) in [(64, 256, 64), (512, 700, 480), (512, 4096, 1024)] {
        let capacity = following_capacity(RATE, Samples::new(long), Samples::new(write));
        let (mut writer, end) =
            queue::<f32>(ChannelMap::MONO, capacity, RATE).expect("the queue is made");
        let mut end = end.follow(Samples::new(write));
        let readings = end.readings();
        let mut reader = end
            .prepare(RATE, Samples::new(read))
            .expect("the queue is large enough");
        let mut out = PlanesBuf::<f32>::zero(ChannelCount::MONO, Samples::new(long));
        let (mut time, mut written, mut silent) = (0, 0, 0);
        while time < 48_000 * 60 {
            let frames = if time < 48_000 * 3 { read } else { long };
            while written + write <= time + frames {
                assert!(
                    writer.push(mono(&vec![0.5; write])).is_ok(),
                    "reads of {long} for {read}"
                );
                written += write;
            }
            let mut planes = out.as_planes_mut();
            let mut planes = planes.slice_mut(0..frames);
            reader
                .read(Frame::new(time as u64), &mut planes)
                .expect("the queue holds the read");
            if time >= 48_000 {
                silent += out.as_planes().plane(0)[..frames]
                    .iter()
                    .filter(|x| x.abs() < 0.25)
                    .count();
            }
            time += frames;
        }
        // One refill at the most, where the queue had not the read's input.
        assert!(
            silent <= target(long, write) + long,
            "reads of {long} for {read}: {silent}"
        );
        let target = target(long, write);
        assert!(readings.lead().get() + write + long >= target);
    }
}
