//! What a reading end refuses when a reader is prepared, and that one can be prepared again.

use crate::support::{RATE, Rig, Setup, exact, following, mono, ramp};
use tutti_audio_queue::{QueueError, queue};
use tutti_buffers::ChannelMap;
use tutti_units::{SampleRate, Samples};

/// Why `end` refuses a reader of blocks of `block` at `rate`.
fn refusal<F: tutti_buffers::Float>(
    end: &mut impl Setup<F>,
    rate: SampleRate,
    block: usize,
) -> QueueError {
    end.reader(rate, block).err().expect("a refusal")
}

#[test]
fn a_reader_at_another_rate_is_refused_by_name_with_both_rates() {
    let (mut plain, _writer) = exact::<f32>(ChannelMap::MONO, Samples::new(64), RATE);
    let error = refusal(&mut plain, SampleRate::HZ_44100, 64);
    assert_eq!(
        error,
        QueueError::RateMismatch {
            queue: RATE,
            reader: SampleRate::HZ_44100
        }
    );
    let text = error.to_string();
    assert!(text.contains("48000") && text.contains("44100"), "{text}");

    let (mut following, _writer, _readings) = following::<f32>(
        ChannelMap::MONO,
        Samples::new(4096),
        RATE,
        Samples::new(256),
    );
    assert_eq!(refusal(&mut following, SampleRate::HZ_44100, 64), error);
}

/// The queue must hold the target 300, the resampler's delay of 32 and the input of a block of 64
/// at 1000 ppm over unity (64.064, so 65 frames, and the resampler's two frames of margin).
#[test]
fn a_queue_too_small_for_the_target_the_delay_and_a_block_is_refused_with_need_and_have() {
    let (mut bench, _writer, _readings) =
        following::<f32>(ChannelMap::MONO, Samples::new(380), RATE, Samples::new(300));
    let QueueError::TooSmall { need, have } = refusal(&mut bench, RATE, 64) else {
        panic!("not refused as too small");
    };
    assert_eq!(have, Samples::new(380));
    let floor = 300 + 32 + 65;
    assert!(
        (floor..=floor + 4).contains(&need.get()),
        "the queue needs {} frames, the analytic figure is {floor}",
        need.get()
    );
    // A queue of exactly what was asked is accepted.
    let (mut fits, _writer, _readings) =
        following::<f32>(ChannelMap::MONO, need, RATE, Samples::new(300));
    assert!(fits.reader(RATE, 64).is_ok());
}

#[test]
fn the_error_text_names_need_and_have() {
    let error = QueueError::TooSmall {
        need: Samples::new(500),
        have: Samples::new(400),
    };
    let text = error.to_string();
    assert!(text.contains("500") && text.contains("400"), "{text}");
}

/// Prepared, dropped, prepared again at another block size: the frames keep flowing from where
/// the queue was, and a prepare while a reader is alive is refused.
#[test]
fn an_exact_reader_is_made_again_once_the_one_before_is_dropped_and_not_before() {
    let (mut bench, mut writer) = exact::<f32>(ChannelMap::MONO, Samples::new(256), RATE);
    writer.push(mono(&ramp::<f32>(0, 100))).unwrap();
    let mut rig = Rig::new(&mut bench, 32);
    assert_eq!(rig.block(32)[0], ramp::<f32>(0, 32));
    assert_eq!(refusal(&mut bench, RATE, 32), QueueError::AlreadyPrepared);
    drop(rig);
    let mut again = Rig::new(&mut bench, 16);
    assert_eq!(again.block(16)[0], ramp::<f32>(32, 16));
    assert_eq!(again.block(16)[0], ramp::<f32>(48, 16));
}

#[test]
fn a_following_reader_is_made_again_with_a_new_block_size() {
    let (mut bench, mut writer, readings) = following::<f32>(
        ChannelMap::MONO,
        Samples::new(4096),
        RATE,
        Samples::new(256),
    );
    writer.push(mono(&ramp::<f32>(0, 2000))).unwrap();
    let mut rig = Rig::new(&mut bench, 64);
    rig.block(64);
    assert_eq!(refusal(&mut bench, RATE, 64), QueueError::AlreadyPrepared);
    let before = readings.fill();
    drop(rig);
    let mut again = Rig::new(&mut bench, 128);
    again.block(128);
    // The queue went on from where it was: the fill fell by about the frames the blocks read.
    assert!(
        readings.fill() < before,
        "{:?} {:?}",
        readings.fill(),
        before
    );
    assert_eq!(readings.losses(), tutti_units::Samples::ZERO);
    // A rate that no longer matches is still refused on the second prepare.
    drop(again);
    assert!(matches!(
        refusal(&mut bench, SampleRate::HZ_44100, 64),
        QueueError::RateMismatch { .. }
    ));
}

#[test]
fn a_block_of_no_frames_is_refused() {
    let (mut end, _writer, _readings) = following::<f32>(
        ChannelMap::MONO,
        Samples::new(4096),
        RATE,
        Samples::new(256),
    );
    assert_eq!(refusal(&mut end, RATE, 0), QueueError::ZeroBlock);
    assert!(end.reader(RATE, 64).is_ok(), "nothing was taken");
}

/// A refusal for a queue too small gives the queue back: a second try says the same.
#[test]
fn a_refused_reader_leaves_the_queue_with_its_end() {
    let (mut end, _writer, _readings) =
        following::<f32>(ChannelMap::MONO, Samples::new(100), RATE, Samples::new(300));
    let first = refusal(&mut end, RATE, 64);
    assert!(matches!(first, QueueError::TooSmall { .. }), "{first:?}");
    assert_eq!(refusal(&mut end, RATE, 64), first);
}

#[test]
fn a_queue_of_more_bytes_than_memory_can_address_is_refused() {
    for capacity in [usize::MAX, isize::MAX as usize / 4] {
        let capacity = Samples::new(capacity);
        let refused = queue::<f32>(ChannelMap::STEREO, capacity, RATE);
        assert_eq!(refused.err(), Some(QueueError::TooLarge { capacity }));
    }
}

/// Sizes no queue can hold are refused before anything is allocated for them.
#[test]
fn a_huge_block_or_target_is_refused() {
    let (mut end, _writer, _readings) = following::<f32>(
        ChannelMap::MONO,
        Samples::new(4096),
        RATE,
        Samples::new(256),
    );
    for block in [4097, usize::MAX / 2, usize::MAX] {
        assert_eq!(
            refusal(&mut end, RATE, block),
            QueueError::BlockTooLong {
                block: Samples::new(block),
                have: Samples::new(4096)
            }
        );
    }
    let (mut huge, _writer, _readings) = following::<f32>(
        ChannelMap::MONO,
        Samples::new(4096),
        RATE,
        Samples::new(usize::MAX),
    );
    let refused = refusal(&mut huge, RATE, 64);
    assert!(
        matches!(refused, QueueError::TooSmall { .. }),
        "{refused:?}"
    );
}
