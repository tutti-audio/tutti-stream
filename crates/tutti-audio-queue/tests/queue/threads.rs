//! A reader dropped on one thread while the next is made on another, under a writer that does not
//! stop.

use crate::support::{RATE, mono};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tutti_audio_queue::{QueueError, ReadError, queue};
use tutti_buffers::{ChannelCount, ChannelMap, PlanesBuf};
use tutti_units::{Frame, Samples};

/// The readers made one after another.
const READERS: usize = 2_000;
/// What the test may take at the most: it fails rather than hangs.
const LIMIT: Duration = Duration::from_secs(60);

/// Writes ramps until told to stop; calls `make` for one reader after another, each read once and
/// then dropped on another thread while the next is being made.
fn race<R: Send>(
    mut push: impl FnMut() + Send,
    mut make: impl FnMut() -> Result<R, QueueError>,
    mut read: impl FnMut(&mut R),
) {
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + LIMIT;
    thread::scope(|scope| {
        let (old, dropped) = mpsc::channel::<R>();
        scope.spawn(move || dropped.into_iter().for_each(drop));
        scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
                push();
                thread::yield_now();
            }
        });
        for made in 0..READERS {
            let mut reader = loop {
                match make() {
                    Ok(reader) => break reader,
                    // The one before is not gone yet.
                    Err(QueueError::AlreadyPrepared) => thread::yield_now(),
                    Err(error) => panic!("reader {made}: {error}"),
                }
                assert!(Instant::now() < deadline, "reader {made} was never made");
            };
            read(&mut reader);
            old.send(reader).expect("the dropping thread runs");
        }
        stop.store(true, Ordering::Relaxed);
    });
}

/// Frames come once each and in order, whichever reader gets them.
#[test]
fn exact_readers_hand_the_queue_on_across_threads() {
    let (mut writer, end) =
        queue::<f64>(ChannelMap::MONO, Samples::new(1024), RATE).expect("the queue is made");
    let mut end = end.exact();
    let mut next = 1.0_f64;
    let mut last = 0.0_f64;
    let mut out = PlanesBuf::<f64>::zero(ChannelCount::MONO, Samples::new(64));
    race(
        move || {
            let block: Vec<f64> = (0..32).map(|n| next + f64::from(n)).collect();
            if writer.push(mono(&block)).is_ok() {
                next += 32.0;
            }
        },
        || end.prepare(RATE),
        |reader| {
            let read: Result<(), ReadError> = reader.read(Frame::new(0), &mut out.as_planes_mut());
            read.expect("served");
            for &x in out.as_planes().plane(0).iter().filter(|&&x| x != 0.0) {
                assert_eq!(x, last + 1.0);
                last = x;
            }
        },
    );
    assert!(last > 0.0, "nothing was read");
}

#[test]
fn following_readers_hand_the_queue_on_across_threads() {
    let (mut writer, end) =
        queue::<f32>(ChannelMap::MONO, Samples::new(4096), RATE).expect("the queue is made");
    let mut end = end.follow(Samples::new(128));
    let readings = end.readings();
    let mut out = PlanesBuf::<f32>::zero(ChannelCount::MONO, Samples::new(64));
    let mut heard = 0;
    race(
        move || {
            let _full = writer.push(mono(&[0.5_f32; 64]));
        },
        || end.prepare(RATE, Samples::new(64)),
        |reader| {
            reader
                .read(Frame::new(0), &mut out.as_planes_mut())
                .expect("served");
            heard += out
                .as_planes()
                .plane(0)
                .iter()
                .filter(|&&x| x > 0.25)
                .count();
        },
    );
    assert!(heard > 0, "nothing was read");
    assert!(readings.fill() <= Samples::new(4096));
}
