//! The following reader against analytic figures: the fill the loop holds and the ratio it
//! converges at for a drifting producer, the delay at equal rates, a sine's frequency, the losses
//! of a dry queue and the allocation of a block.
//!
//! A producer's clock is a count of frames pushed per block, so no test reads a clock.

use crate::support::{PEAK, RATE, Rig, following, mono, ramp, response, tone, write_for};
use std::f64::consts::TAU;
use tutti_audio_queue::{
    ClockRatio, FollowReadings, LoopBandwidth, OUTPUT_DELAY, PushError, WidthMismatch, Writer,
};
use tutti_buffers::{ChannelCount, ChannelMap, Interleaved};
use tutti_units::Samples;

const BLOCK: usize = 64;
const TARGET: usize = 512;
const CAPACITY: usize = 4096;

/// A following reader at 48 kHz over a mono queue, prepared for blocks of `BLOCK`, with the queue
/// holding `TARGET - BLOCK + 1` frames of `signal` to start: the first block's push makes the fill
/// the target and the frame the resampler takes ahead.
struct Bench {
    rig: Rig<f64>,
    writer: Writer<f64>,
    readings: FollowReadings,
    /// The frames the producer has written: the frame `n` of its stream is `signal(n)`.
    written: usize,
    /// The drift of the producer, `d`: it writes `1 + d` frames per output frame.
    drift: f64,
    /// The output frames read.
    given: usize,
    /// The frames in the queue before the first block's push.
    start: usize,
}

impl Bench {
    fn new(drift_ppm: f64, bandwidth: LoopBandwidth, signal: &dyn Fn(usize) -> f64) -> Self {
        let (end, writer, readings) = following::<f64>(
            ChannelMap::MONO,
            Samples::new(CAPACITY),
            RATE,
            write_for(TARGET, BLOCK),
        );
        let rig = Rig::new(&mut end.with_bandwidth(bandwidth), BLOCK);
        let mut bench = Self {
            rig,
            writer,
            readings,
            written: 0,
            drift: drift_ppm * 1e-6,
            given: 0,
            start: TARGET - BLOCK + 1,
        };
        bench.push_to(TARGET - BLOCK + 1, signal);
        bench
    }

    /// The frames the producer has produced by the output frame `given`: the queue's start and
    /// `floor(given (1 + d))`.
    fn produced(&self, given: usize) -> usize {
        self.start + (given as f64 * (1.0 + self.drift)).floor() as usize
    }

    fn push_to(&mut self, total: usize, signal: &dyn Fn(usize) -> f64) -> bool {
        let frames: Vec<f64> = (self.written..total).map(signal).collect();
        let pushed = self.writer.push(mono(&frames)).is_ok();
        if pushed {
            self.written = total;
        }
        pushed
    }

    /// One block: the producer's frames up to the end of it are written, then it is read. Returns
    /// the output and whether the push was accepted.
    fn step(&mut self, signal: &dyn Fn(usize) -> f64) -> (Vec<f64>, bool) {
        self.given += BLOCK;
        let total = self.produced(self.given);
        let pushed = self.push_to(total, signal);
        (self.rig.block(BLOCK).remove(0), pushed)
    }
}

fn silence(_: usize) -> f64 {
    0.0
}

/// The loop's response, in frames and in ratio, against the model of `FillController`. The first
/// second, 750 blocks of 64, is read at unity and gives the set point, the mean fill of it, by
/// when a producer `d` fast has moved the fill on by `d 375.5 64` frames past it (19 at 800 ppm):
/// `e0`. From there the fill is off the set point by `d / w` times [`response`], a peak of
/// `0.452 d / w` at `t = 0.82 / w`, and `e0` times its derivative, and the ratio approaches
/// `1 + d`. At the default 0.05 Hz (`w = 2 pi 0.05 / 48000`), where `e0` asks the ratio for no more
/// than `2 w e0`, 250 ppm, inside the band, the loop converges within `8 / w`, 1.2 million frames,
/// 19 100 blocks of 64; the window is the thousand from 20 000 blocks after the loop closes.
///
/// The fill is read in whole frames at the start of a block, after the producer's push of up to
/// `BLOCK` frames and before the resampler's read of `chunk * ratio` plus a whole frame, so it lies
/// within 5 frames of the model: a frame for the whole-frame fill, a frame each for the push and
/// the read, one for the rounding of the ratio's dither and one for the set point's to a frame. The
/// mean ratio over the window is within 6 ppm of `1 + d`: the dither of `2 w` (13 ppm at this
/// bandwidth) averages out over a thousand blocks to the rest.
fn follows(drift_ppm: f64) {
    let d = drift_ppm * 1e-6;
    let w = TAU * 0.05 / RATE.get();
    let mut bench = Bench::new(drift_ppm, LoopBandwidth::DEFAULT, &silence);
    let peak = d.abs() * PEAK.0 / w;
    // The block after the first second, and how far the fill then is past the set point. A slow
    // producer's first block is a frame short of the start, which comes a block later.
    let closes = 750 + usize::from(drift_ppm < 0.0);
    let e0 = d * (closes as f64 - 374.5) * BLOCK as f64;
    let (converge, window) = (closes + 20_000, 1000);
    let (mut widest, mut ratio_sum, mut fill_sum) = (0.0f64, 0.0, 0.0);
    let mut losses_after_converging = Samples::ZERO;
    let mut set_point = TARGET as f64;
    for k in 0..converge + window {
        let (_, pushed) = bench.step(&silence);
        assert!(
            pushed,
            "{drift_ppm} ppm: the queue refused a push at block {k}"
        );
        let (fill, ratio) = (
            bench.readings.fill().get() as f64,
            bench.readings.ratio().get(),
        );
        // The first second is read at unity; its end states the set point in the lead.
        if k < closes {
            assert_eq!(ratio, 1.0, "block {k}");
            set_point = (bench.readings.lead().get() - OUTPUT_DELAY.get()) as f64;
            continue;
        }
        let error = fill - set_point;
        // The model's error at the block, with the quantisation allowance and a frame for the set
        // point's rounding.
        let t = ((k - closes) * BLOCK) as f64;
        let (ramp, slope) = response(w * t);
        let model = ramp * d / w + e0 * (1.0 - slope);
        assert!(
            (error - model).abs() <= 5.0,
            "{drift_ppm} ppm, block {k}: the fill is {error} frames off the target, the model {model}"
        );
        widest = widest.max(error.abs());
        if k == converge {
            losses_after_converging = bench.readings.losses();
        }
        if k >= converge {
            ratio_sum += ratio;
            fill_sum += error;
        }
    }
    assert!(
        widest <= peak + e0.abs() + 4.0,
        "{drift_ppm} ppm: the fill strays {widest} frames, the peak is {peak}"
    );
    let mean = ratio_sum / window as f64;
    assert!(
        (mean - (1.0 + d)).abs() < 6e-6,
        "{drift_ppm} ppm: the mean ratio is {mean}"
    );
    // Under 1% of the peak after 8 / w, within the frame the fill is read to and the frame the
    // set point is stated to.
    let mean_error = fill_sum / window as f64;
    assert!(
        mean_error.abs() <= 0.01 * peak + 1.0,
        "{drift_ppm} ppm: the mean fill is {mean_error} frames off the target"
    );
    assert_eq!(
        bench.readings.losses(),
        losses_after_converging,
        "{drift_ppm} ppm: frames were lost after converging"
    );
    assert_eq!(bench.readings.losses(), Samples::ZERO);
}

#[test]
fn a_producer_50_ppm_fast_is_followed_and_nothing_is_lost() {
    follows(50.0);
}

#[test]
fn a_producer_50_ppm_slow_is_followed_and_nothing_is_lost() {
    follows(-50.0);
}

#[test]
fn a_producer_800_ppm_fast_is_followed_and_nothing_is_lost() {
    follows(800.0);
}

#[test]
fn a_producer_800_ppm_slow_is_followed_and_nothing_is_lost() {
    follows(-800.0);
}

/// A producer 2% fast is beyond the band: the ratio holds at the end of it (1000 ppm), the fill
/// grows by the 1.9% the band cannot take and nothing is lost until the queue is full, when it
/// refuses the push, which the writer sees.
#[test]
fn a_producer_past_the_band_pins_the_ratio_and_fills_the_ring() {
    let mut bench = Bench::new(20_000.0, LoopBandwidth::MAX, &silence);
    let mut refused = 0;
    for _ in 0..1000 {
        refused += usize::from(!bench.step(&silence).1);
    }
    assert_eq!(bench.readings.ratio(), ClockRatio::MAX);
    assert_eq!(refused, 0, "the queue is not full yet");
    assert_eq!(bench.readings.losses(), Samples::ZERO);
    let mut fullest = 0;
    for _ in 0..3000 {
        refused += usize::from(!bench.step(&silence).1);
        fullest = fullest.max(bench.readings.fill().get());
    }
    assert!(refused > 0, "the queue never refused a push");
    assert!(fullest > CAPACITY - 2 * BLOCK, "the fill reached {fullest}");
}

/// A producer 2% slow is beyond the band: the ratio holds at the other end, the queue runs dry
/// and the missing frames are counted.
#[test]
fn a_producer_below_the_band_pins_the_ratio_and_runs_the_ring_dry() {
    let mut bench = Bench::new(-20_000.0, LoopBandwidth::MAX, &silence);
    for _ in 0..4000 {
        bench.step(&silence);
    }
    assert_eq!(bench.readings.ratio(), ClockRatio::MIN);
    assert!(bench.readings.losses() > Samples::ZERO);
    assert_eq!(bench.readings.losses(), bench.writer.losses());
}

/// At equal rates the fill stays on the target, so the ratio stays at 1 and the output is the
/// input delayed by `OUTPUT_DELAY`: a sum of sines at 440 Hz, 3 kHz and 10 kHz, each 0.3, in the
/// passband of the sinc (0.95 of Nyquist, 22.8 kHz). Each output frame is within 5e-3 of the input
/// `OUTPUT_DELAY` (31) frames before it, against 0.48 for the input a frame earlier: the passband
/// ripple of the 64-tap sinc at 10 kHz (3.8e-3 measured) and the interpolation between the 128
/// points it is tabulated at.
#[test]
fn equal_rates_give_the_input_delayed_by_the_output_delay() {
    let signal = |n: usize| {
        [440.0, 3000.0, 10_000.0]
            .iter()
            .map(|f| 0.3 * (TAU * f * n as f64 / RATE.get()).sin())
            .sum()
    };
    let mut bench = Bench::new(0.0, LoopBandwidth::DEFAULT, &signal);
    let mut out = Vec::new();
    for _ in 0..200 {
        out.extend(bench.step(&signal).0);
        // The fill is the target at the start of every block, so the ratio stays on unity.
        assert!(bench.readings.ratio().to_ppm().abs() < 20.0);
    }
    let delay = OUTPUT_DELAY.get();
    let worst = (2 * BLOCK..out.len())
        .map(|m| (out[m] - signal(m - delay)).abs())
        .fold(0.0, f64::max);
    assert!(worst < 5e-3, "the output is {worst} from the delayed input");
    assert_eq!(bench.readings.losses(), Samples::ZERO);
}

/// The lead the readings state is the target and the delay.
#[test]
fn the_lead_is_the_target_and_the_resamplers_delay() {
    let (mut end, _writer, readings) = following::<f32>(
        ChannelMap::MONO,
        Samples::new(CAPACITY),
        RATE,
        write_for(TARGET, BLOCK),
    );
    assert_eq!(readings.lead(), Samples::ZERO);
    let _rig = Rig::new(&mut end, BLOCK);
    assert_eq!(readings.lead(), Samples::new(TARGET + OUTPUT_DELAY.get()));
    assert_eq!(OUTPUT_DELAY, Samples::new(31));
}

/// A 1 kHz sine of amplitude 1 in the reader's time (the producer's frame `n` is sampled at
/// `n / (1 + d)` output frames), 50 ppm either way off, followed at the default bandwidth: after
/// the loop has converged, 30 000 blocks, the output is that sine, 0.001 from amplitude 1 and
/// within 5e-8 cycles per frame (2.4 mHz, 2.4 ppm) of 1 kHz, measured from the phase moved over
/// 4800 frames between two windows of 100 cycles.
#[test]
fn a_sine_passes_at_its_own_frequency_whichever_way_the_producer_drifts() {
    let cycles = 1000.0 / RATE.get();
    for ppm in [50.0, -50.0] {
        let d = ppm * 1e-6;
        let signal = move |n: usize| (TAU * cycles * n as f64 / (1.0 + d)).sin();
        let mut bench = Bench::new(ppm, LoopBandwidth::DEFAULT, &signal);
        let mut out = Vec::new();
        for _ in 0..30_000 {
            out.extend(bench.step(&signal).0);
        }
        let window = 4800;
        let from = out.len() - 2 * window;
        let (amplitude, early) = tone(&out, cycles, from, window);
        let (_, late) = tone(&out, cycles, from + window, window);
        assert!(
            (amplitude - 1.0).abs() < 1e-3,
            "{ppm} ppm: the amplitude is {amplitude}"
        );
        let moved = (late - early + std::f64::consts::PI).rem_euclid(TAU) - std::f64::consts::PI;
        let error = moved / (TAU * window as f64);
        assert!(
            error.abs() < 5e-8,
            "{ppm} ppm: the frequency is {error:e} cycles per frame off"
        );
    }
}

/// Until the queue has the target and the frame the resampler takes ahead the output is silence,
/// the ratio is unity and nothing is counted, however long it takes.
#[test]
fn nothing_plays_and_nothing_is_lost_until_the_ring_has_the_target() {
    let mut bench = Following::new(TARGET, BLOCK);
    bench.push(TARGET, 0.5);
    for _ in 0..1000 {
        assert_eq!(bench.rig.block(BLOCK)[0], [0.0; BLOCK]);
    }
    assert_eq!(bench.readings.fill(), Samples::new(TARGET));
    assert_eq!(bench.readings.ratio(), ClockRatio::UNITY);
    assert_eq!(bench.readings.losses(), Samples::ZERO);
    bench.push(1, 0.5);
    let out = bench.rig.block(BLOCK).remove(0);
    assert!(out[BLOCK - 1] > 0.4, "the reader did not start: {out:?}");
}

/// A queue with more than the target when the reader starts is read from the target's distance
/// behind the newest frame: of 3000 frames of a ramp at a target of 512, output frame `m` is frame
/// `3000 - 513 + m - 31`, within the frame that the sinc's ripple on a value of 3000 allows. The
/// older frames are no loss.
#[test]
fn a_start_plays_the_targets_distance_behind_the_newest_frame() {
    let mut bench = Following::new(TARGET, BLOCK);
    bench.writer.push(mono(&ramp::<f64>(0, 3000))).unwrap();
    let mut out = bench.rig.block(BLOCK).remove(0);
    assert_eq!(bench.readings.fill(), Samples::new(TARGET));
    for _ in 0..4 {
        out.extend(bench.rig.block(BLOCK).remove(0));
    }
    let first = 3000.0 - (TARGET + 1) as f64 - 31.0;
    // From frame 64 the window has only frames of the ramp.
    for (m, got) in out.iter().enumerate().skip(64) {
        let want = first + m as f64;
        assert!((got - want).abs() < 1.0, "frame {m} is {got}, not {want}");
    }
    assert_eq!(bench.readings.losses(), Samples::ZERO);
}

/// A producer that stops runs the queue dry. The block that finds too few frames counts what it
/// lacked, every block of silence from then counts whole, a queue under the target does not play,
/// and the block that finds the target counts nothing more.
#[test]
fn a_ring_that_ran_dry_counts_every_frame_until_it_plays_again() {
    let mut bench = Following::new(TARGET, BLOCK);
    // 513 frames are one read of 65 and seven of 64; 60 more are 4 short of a ninth.
    bench.push(TARGET + 1, 1.0);
    bench.rig.block(BLOCK);
    bench.push(60, 1.0);
    for _ in 0..7 {
        bench.rig.block(BLOCK);
    }
    assert_eq!(bench.readings.losses(), Samples::ZERO);
    bench.rig.block(BLOCK);
    assert_eq!(bench.readings.losses(), Samples::new(4));
    for k in 1..=5 {
        assert_eq!(bench.rig.block(BLOCK)[0], [0.0; BLOCK]);
        assert_eq!(bench.readings.losses(), Samples::new(4 + k * BLOCK));
    }
    bench.push(TARGET, 1.0);
    assert_eq!(bench.rig.block(BLOCK)[0], [0.0; BLOCK]);
    let lost = Samples::new(4 + 6 * BLOCK);
    assert_eq!(bench.readings.losses(), lost);
    bench.push(1, 1.0);
    assert!(bench.rig.block(BLOCK)[0][BLOCK - 1] > 0.9);
    assert_eq!(bench.readings.losses(), lost);
    assert_eq!(bench.writer.losses(), lost);
}

/// A start after the queue ran dry reads none of what the resampler's window had: after a signal of
/// 1 that ran out 4 frames short of a block, a queue of zeros plays zeros.
#[test]
fn a_new_start_empties_the_resamplers_window() {
    let mut bench = Following::new(TARGET, BLOCK);
    bench.push(TARGET + 1, 1.0);
    bench.rig.block(BLOCK);
    bench.push(60, 1.0);
    for _ in 0..8 {
        bench.rig.block(BLOCK);
    }
    assert_eq!(bench.readings.losses(), Samples::new(4));
    bench.push(TARGET + 1, 0.0);
    for _ in 0..4 {
        assert_eq!(bench.rig.block(BLOCK)[0], [0.0; BLOCK]);
    }
}

/// A gap does not change the producer's clock: the loop keeps what it learned of it, and the first
/// block after the gap reads at the drift again, within 100 ppm, not at unity.
#[test]
fn a_new_start_keeps_the_ratio_the_loop_learned() {
    // At the default bandwidth, where running dry moves the integral by under 6 ppm at this target.
    let mut bench = Bench::new(500.0, LoopBandwidth::DEFAULT, &silence);
    for _ in 0..30_000 {
        bench.step(&silence);
    }
    for _ in 0..20 {
        bench.rig.block(BLOCK);
    }
    assert!(
        bench.readings.losses() > Samples::ZERO,
        "the queue did not run dry"
    );
    assert!(bench.push_to(bench.written + TARGET + 1, &silence));
    bench.rig.block(BLOCK);
    assert_eq!(bench.readings.fill(), Samples::new(TARGET));
    let ppm = bench.readings.ratio().to_ppm();
    assert!((ppm - 500.0).abs() < 100.0, "the ratio is {ppm} ppm");
}

/// The target is what a block reads at the top of the band and two frames (67 for 64), the block
/// and the write, and 5 ms, which the lead states; a producer of a block at a time is then played
/// without a loss.
#[test]
fn the_target_is_made_of_the_read_the_write_and_the_reserve() {
    const GOAL: usize = 67 + 64 + 64 + 240;
    let mut bench = Following::new(GOAL, BLOCK);
    assert_eq!(bench.readings.lead(), Samples::new(GOAL) + OUTPUT_DELAY);
    bench.push(GOAL + 1 - BLOCK, 0.5);
    for _ in 0..500 {
        bench.push(BLOCK, 0.5);
        assert!(bench.rig.block(BLOCK)[0][BLOCK - 1] > 0.4);
    }
    assert_eq!(bench.readings.losses(), Samples::ZERO);
}

/// A producer of 1024 frames a push against blocks of 64, fast, level and slow by 800 ppm: from
/// the first block that plays, the distance from the newest frame to the output at the start of a
/// block (the fill and the delay) is within a push and a block of the lead, which is the target's
/// for the first second and the mean's from then.
#[test]
fn the_lead_holds_from_the_first_block_within_a_push_and_a_block() {
    const PUSH: usize = 1024;
    const GOAL: usize = 2048;
    for drift_ppm in [-800.0, 0.0, 800.0] {
        let mut bench = Following::new(GOAL, BLOCK);
        let drift = drift_ppm * 1e-6;
        let (mut written, mut first, mut widest) = (0, None, 0);
        // 100 s, past where the loop has learned the drift.
        for k in 0..75_000 {
            let due = (k as f64 * BLOCK as f64 * (1.0 + drift)) as usize;
            while written < due + PUSH {
                bench.push(PUSH, 0.0);
                written += PUSH;
            }
            bench.rig.block(BLOCK);
            if first.is_none() && bench.readings.fill() == Samples::new(GOAL) {
                first = Some(k);
            }
            if first.is_some() {
                let distance = bench.readings.fill() + OUTPUT_DELAY;
                widest = widest.max(distance.get().abs_diff(bench.readings.lead().get()));
            }
        }
        assert!(first.is_some_and(|k| k < 40), "{drift_ppm} ppm: {first:?}");
        assert!(
            widest <= PUSH + BLOCK,
            "{drift_ppm} ppm: the lead was {widest} frames off"
        );
        assert_eq!(bench.readings.losses(), Samples::ZERO, "{drift_ppm} ppm");
    }
}

/// A 1 kHz sine pushed 1024 frames at a time, level with the reader, comes out without the
/// warble of its pushes. A ratio that swings by less than 10 ppm peak to peak at the rate of the
/// pushes, `f = 48000 / 1024` = 46.875 Hz, modulates the phase of 1 kHz by at most
/// `1000 * 5e-6 / f` radians, so each first sideband is under half that, 5.4e-5 of the carrier
/// (-85 dB). Without the low-pass on the fill the ratio swings by the whole band and the sideband
/// is 1e-2. The window holds whole cycles of the carrier and of every sideband.
#[test]
fn a_sine_pushed_in_blocks_of_1024_has_no_sidebands_of_the_pushes() {
    const PUSH: usize = 1024;
    let cycles = 1000.0 / RATE.get();
    let push_cycles = 1.0 / PUSH as f64;
    let window = 48 * PUSH;
    let mut bench = Following::new(4096, BLOCK);
    let (mut written, mut out) = (0, Vec::with_capacity(window));
    // 100 s, long after the loop has closed.
    let blocks = 75_000;
    for k in 0..blocks {
        while written < 4096 + k * BLOCK + 1 {
            let frames: Vec<f64> = (written..written + PUSH)
                .map(|n| (TAU * cycles * n as f64).sin())
                .collect();
            bench
                .writer
                .push(mono(&frames))
                .expect("the queue has room");
            written += PUSH;
        }
        let block = bench.rig.block(BLOCK).remove(0);
        if k >= blocks - window / BLOCK {
            out.extend(block);
        }
    }
    assert_eq!(bench.readings.losses(), Samples::ZERO);
    let (carrier, _) = tone(&out, cycles, 0, window);
    let bound = 1000.0 * 5e-6 / (RATE.get() / PUSH as f64) / 2.0;
    for k in 1..=8 {
        for side in [-1.0, 1.0] {
            let at = cycles + side * f64::from(k) * push_cycles;
            let (amplitude, _) = tone(&out, at, 0, window);
            assert!(
                amplitude / carrier < bound,
                "sideband {side} {k}: {} of {bound}",
                amplitude / carrier
            );
        }
    }
}

/// The frames a queue runs out by before a gap are no drift: the low-pass has passed little of them
/// on when the gap comes and forgets them at the new start, so the ratio after it is off by under
/// 1 ppm of what it was (the fill read without the low-pass moves the loop's integral by 90 ppm).
#[test]
fn a_gap_hardly_moves_what_the_loop_learned() {
    let mut bench = Following::new(2048, BLOCK);
    bench.push(2048 + 1, 0.0);
    for _ in 0..1000 {
        bench.rig.block(BLOCK);
        bench.push(BLOCK, 0.0);
    }
    let before = bench.readings.ratio().to_ppm();
    for _ in 0..100 {
        bench.rig.block(BLOCK);
    }
    assert!(
        bench.readings.losses() > Samples::ZERO,
        "the queue did not run dry"
    );
    bench.push(2048 + 1, 0.0);
    bench.rig.block(BLOCK);
    let after = bench.readings.ratio().to_ppm();
    assert!(
        (after - before).abs() < 1.0,
        "the ratio was {before} ppm and is {after}"
    );
}

/// How far the delay of a producer level with the reader moves from what it is when the reader
/// starts, at worst within 15 seconds: the producer has `push` frames every `push` frames of
/// time, and the reader reads `callback` frames at once, in blocks of `block`, when every push
/// finished by then is in. The delay is the output frame less the input frame of the reader's
/// position. With `gap`, the producer first runs for 5 seconds, then stops until the queue is dry,
/// and the delay is of the start that follows.
fn delay_moves(push: usize, callback: usize, block: usize, gap: bool) -> f64 {
    const GOAL: usize = 2048;
    let mut bench = Following::new(GOAL, block);
    let positions = bench.readings.positions();
    // The reader's frame, the frames the producer has finished and the ones it dropped to stop.
    let (mut now, mut written, mut stopped) = (0, 0, 0);
    let mut run =
        |bench: &mut Following, seconds: usize, producing: bool, first: &mut Option<f64>| {
            let mut widest = 0.0f64;
            let until = now + seconds * 48_000;
            while now < until {
                while written + stopped + push <= now {
                    if producing {
                        bench.push(push, 0.0);
                        written += push;
                    } else {
                        stopped += push;
                    }
                }
                for _ in 0..callback / block {
                    let before = positions.latest();
                    bench.rig.block(block);
                    now += block;
                    let Some(position) = positions.latest().filter(|&p| Some(p) != before) else {
                        continue;
                    };
                    let delay = position.output.get() as f64 - position.input.get();
                    widest = widest.max((delay - *first.get_or_insert(delay)).abs());
                }
            }
            widest
        };
    if gap {
        run(&mut bench, 5, true, &mut None);
        run(&mut bench, 1, false, &mut None);
        assert!(
            bench.readings.losses() > Samples::ZERO,
            "the queue did not run dry"
        );
    }
    let before = bench.readings.losses();
    let widest = run(&mut bench, 15, true, &mut None);
    if !gap {
        assert_eq!(bench.readings.losses(), before);
    }
    let lead = bench.readings.lead().get();
    assert!(
        lead < GOAL + OUTPUT_DELAY.get(),
        "the set point is not the mean: the lead is {lead}"
    );
    widest
}

/// The cadences of the delay tests: the producer's push, the reader's callback and its block.
const CADENCES: [(usize, usize, usize); 6] = [
    (256, 1024, 512),
    (1024, 256, 256),
    (480, 1024, 512),
    (480, 1024, 128),
    (1024, 1024, 256),
    (256, 256, 64),
];

/// A start keeps the delay it gives: with no drift it moves by at most 11 frames in 15 seconds,
/// the mean of a sawtooth of up to 2048 frames over a second (`D T / (8 W)`), for pushes shorter,
/// longer and unlike the callbacks, and callbacks of several blocks. A loop that kept the target,
/// the top of the sawtooth, moves it by up to half a push.
#[test]
fn a_start_keeps_its_delay_whatever_the_pushes_and_callbacks() {
    for (push, callback, block) in CADENCES {
        let moved = delay_moves(push, callback, block, false);
        assert!(
            moved <= 11.0,
            "pushes of {push}, callbacks of {callback} in {block}: {moved} frames"
        );
    }
}

/// As a first start, the start after a gap.
#[test]
fn a_start_after_a_gap_keeps_its_delay() {
    for (push, callback, block) in CADENCES {
        let moved = delay_moves(push, callback, block, true);
        assert!(
            moved <= 11.0,
            "pushes of {push}, callbacks of {callback} in {block}: {moved} frames"
        );
    }
}

/// A following reader of a mono queue of 16 384 frames, prepared for blocks of `block`.
struct Following {
    rig: Rig<f64>,
    writer: Writer<f64>,
    readings: FollowReadings,
}

impl Following {
    fn new(target: usize, block: usize) -> Self {
        let (mut end, writer, readings) = following::<f64>(
            ChannelMap::MONO,
            Samples::new(16_384),
            RATE,
            write_for(target, block),
        );
        Self {
            rig: Rig::new(&mut end, block),
            writer,
            readings,
        }
    }

    /// Writes `frames` frames of `value`.
    fn push(&mut self, frames: usize, value: f64) {
        self.writer
            .push(mono(&vec![value; frames]))
            .expect("the queue has room");
    }
}

/// A push the queue cannot hold is refused whole and the frames come back.
#[test]
fn the_writer_of_a_following_reader_refuses_a_push_the_ring_cannot_hold() {
    let (_node, mut writer, _readings) =
        following::<f32>(ChannelMap::MONO, Samples::new(100), RATE, Samples::ZERO);
    let frames = ramp::<f32>(0, 101);
    assert!(matches!(
        writer.push(mono(&frames)),
        Err(PushError::Full(_))
    ));
}

/// A view of another width than the following reader's is refused by name, writes nothing and
/// leaves the queue as free as it was.
#[test]
fn the_writer_of_a_following_reader_refuses_a_push_of_the_wrong_width() {
    let (_node, mut writer, _readings) =
        following::<f32>(ChannelMap::MONO, Samples::new(100), RATE, Samples::ZERO);
    let frames = [0.0f32; 8];
    let stereo = Interleaved::new(&frames, ChannelCount::STEREO).unwrap();
    assert_eq!(
        writer.push(stereo).unwrap_err(),
        PushError::Width(WidthMismatch {
            queue: ChannelCount::MONO,
            view: ChannelCount::STEREO,
        })
    );
    assert_eq!(writer.remaining_capacity(), Samples::new(100));
    assert_eq!(writer.losses(), Samples::ZERO);
}

/// `process` allocates and frees nothing through a drifting producer, blocks of every length, the
/// ratio moving every block and a queue that runs dry; the rig runs each call inside
/// `assert_no_alloc`.
#[test]
fn a_block_allocates_nothing_while_the_ratio_moves_and_the_ring_runs_dry() {
    let (end, mut writer, readings) = following::<f32>(
        ChannelMap::STEREO,
        Samples::new(CAPACITY),
        RATE,
        write_for(1500, 512),
    );
    let mut rig = Rig::new(&mut end.with_bandwidth(LoopBandwidth::MAX), 512);
    let frames = vec![0.25_f32; 2 * 1000];
    writer
        .push(tutti_buffers::Interleaved::new(&frames, ChannelMap::STEREO.channels()).unwrap())
        .unwrap();
    // A producer a frame a block fast for some seconds, past the first second, then none.
    let mut moved = false;
    for k in 0..2000 {
        let block = [1, 17, 64, 512, 3, 256][k % 6];
        writer
            .push(
                tutti_buffers::Interleaved::new(
                    &frames[..2 * (block + 1)],
                    ChannelMap::STEREO.channels(),
                )
                .unwrap(),
            )
            .unwrap();
        rig.run(block);
        moved |= readings.ratio() != ClockRatio::UNITY;
    }
    assert!(moved, "the ratio never moved");
    for k in 0..300 {
        rig.run([1, 17, 64, 512, 3, 256][k % 6]);
    }
    assert!(readings.losses() > Samples::ZERO, "the queue never ran dry");
}

/// The longest block the cuts of [`cut`] are made of.
const LONGEST: usize = 256;
/// The target of [`cut`], in blocks of [`LONGEST`].
const CUT_TARGET: usize = 1024;

/// The first `frames` frames a following reader at 1 Hz plays of `signal`, in blocks of `block`,
/// for a producer `drift_ppm` fast whose frames do not follow the blocks: at the block that starts
/// at the output frame `n` it has written `CUT_TARGET + 1 + floor(n (1 + d))` of them.
fn cut(drift_ppm: f64, block: usize, frames: usize, signal: &dyn Fn(usize) -> f64) -> Vec<f64> {
    let (end, mut writer, readings) = following::<f64>(
        ChannelMap::MONO,
        Samples::new(CAPACITY),
        RATE,
        write_for(CUT_TARGET, LONGEST),
    );
    let mut rig = Rig::new(&mut end.with_bandwidth(LoopBandwidth::MAX), LONGEST);
    let drift = drift_ppm * 1e-6;
    let mut written = 0;
    let mut played = Vec::with_capacity(frames + block);
    while played.len() < frames {
        let n = played.len();
        let total = CUT_TARGET + 1 + (n as f64 * (1.0 + drift)).floor() as usize;
        let new: Vec<f64> = (written..total).map(signal).collect();
        writer.push(mono(&new)).expect("the queue has room");
        written = total;
        played.extend(rig.block(block).remove(0));
    }
    assert_eq!(readings.losses(), Samples::ZERO, "blocks of {block}");
    played.truncate(frames);
    played
}

/// At equal rates the fill is the target at the start of every block, so the ratio is exactly 1 and
/// the output is the same, bit for bit, however the stream is cut.
#[test]
fn at_equal_rates_the_output_does_not_depend_on_the_cut() {
    let signal = |n: usize| (TAU * 440.0 * n as f64 / RATE.get()).sin();
    let whole = cut(0.0, LONGEST, 4_096, &signal);
    for block in [1, 7, 64] {
        assert!(
            cut(0.0, block, 4_096, &signal) == whole,
            "blocks of {block} against blocks of {LONGEST}"
        );
    }
}

/// With a drifting producer the ratio follows the fill once per block, so two cuts of one stream
/// read the queue at positions apart: within a frame of each other at every frame, the resolution
/// of the fill the loop reads (0.14 measured). The signal is a ramp, whose sample is the position
/// it was read at.
#[test]
fn a_drifting_producer_is_read_within_a_frame_at_any_cut() {
    let ramp = |n: usize| n as f64;
    // Past 8 / w, 61 000 frames, where the loop has converged.
    let frames = 1 << 16;
    for drift_ppm in [50.0, -800.0] {
        let whole = cut(drift_ppm, LONGEST, frames, &ramp);
        for block in [16, 64] {
            let other = cut(drift_ppm, block, frames, &ramp);
            let apart = whole
                .iter()
                .zip(&other)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f64::max);
            assert!(
                apart <= 1.0,
                "{drift_ppm} ppm, blocks of {block}: the positions are {apart} frames apart"
            );
        }
    }
}
