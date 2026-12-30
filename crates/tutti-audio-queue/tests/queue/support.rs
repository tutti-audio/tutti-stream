//! What the tests of the queue share: a rig over a prepared reader and the signals it is fed.

use std::f64::consts::TAU;

use tutti_audio_queue::{
    ExactEnd, ExactReader, FollowReader, FollowReadings, FollowingEnd, LoopBandwidth, QueueError,
    ReadError, Writer, queue,
};
use tutti_buffers::{ChannelCount, ChannelMap, Float, Interleaved, PlanesBuf, PlanesMut};
use tutti_units::{Frame, SampleRate, Samples};

pub(crate) const RATE: SampleRate = SampleRate::HZ_48000;

/// Either reader.
pub(crate) trait Reading<F: Float> {
    fn read_into(&mut self, at: Frame, out: &mut PlanesMut<'_, F>) -> Result<(), ReadError>;
}

impl<F: Float> Reading<F> for ExactReader<F> {
    fn read_into(&mut self, at: Frame, out: &mut PlanesMut<'_, F>) -> Result<(), ReadError> {
        self.read(at, out)
    }
}

impl<F: Float + rubato::Sample> Reading<F> for FollowReader<F> {
    fn read_into(&mut self, at: Frame, out: &mut PlanesMut<'_, F>) -> Result<(), ReadError> {
        self.read(at, out)
    }
}

/// Either reading end, and the width of its queue.
pub(crate) trait Setup<F: Float> {
    /// A reader for reads of `block` frames at `rate`.
    fn reader(&mut self, rate: SampleRate, block: usize)
    -> Result<Box<dyn Reading<F>>, QueueError>;
    fn channels(&self) -> ChannelCount;
}

pub(crate) struct Exact<F: Float> {
    end: ExactEnd<F>,
    channels: ChannelCount,
}

impl<F: Float + 'static> Setup<F> for Exact<F> {
    fn reader(&mut self, rate: SampleRate, _: usize) -> Result<Box<dyn Reading<F>>, QueueError> {
        Ok(Box::new(self.end.prepare(rate)?))
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }
}

pub(crate) struct Followed<F: Float + rubato::Sample> {
    end: FollowingEnd<F>,
    channels: ChannelCount,
}

impl<F: Float + rubato::Sample + 'static> Setup<F> for Followed<F> {
    fn reader(
        &mut self,
        rate: SampleRate,
        block: usize,
    ) -> Result<Box<dyn Reading<F>>, QueueError> {
        Ok(Box::new(self.end.prepare(rate, Samples::new(block))?))
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }
}

impl<F: Float + rubato::Sample> Followed<F> {
    pub(crate) fn with_bandwidth(self, bandwidth: LoopBandwidth) -> Self {
        Self {
            end: self.end.with_bandwidth(bandwidth),
            channels: self.channels,
        }
    }
}

/// A queue read frame for frame.
pub(crate) fn exact<F: Float>(
    map: ChannelMap,
    capacity: Samples,
    rate: SampleRate,
) -> (Exact<F>, Writer<F>) {
    let (writer, end) = queue(map, capacity, rate).expect("the queue is made");
    let end = Exact {
        end: end.exact(),
        channels: map.channels(),
    };
    (end, writer)
}

/// The frames a following reader at 48 kHz keeps waiting for reads of `read` frames and writes of
/// `write`: the read's input, the read and the write, and 5 ms.
pub(crate) const fn target(read: usize, write: usize) -> usize {
    read + read.div_ceil(1000) + 2 + read + write + 240
}

/// The longest write that makes the target `target` for reads of `read` frames.
pub(crate) fn write_for(target: usize, read: usize) -> Samples {
    Samples::new(target - crate::support::target(read, 0))
}

/// A queue whose reader follows its writer.
pub(crate) fn following<F: Float + rubato::Sample>(
    map: ChannelMap,
    capacity: Samples,
    rate: SampleRate,
    longest_write: Samples,
) -> (Followed<F>, Writer<F>, FollowReadings) {
    let (writer, end) = queue(map, capacity, rate).expect("the queue is made");
    let end = end.follow(longest_write);
    let readings = end.readings();
    let end = Followed {
        end,
        channels: map.channels(),
    };
    (end, writer, readings)
}

/// A prepared reader, read block by block at frame 0, 1, ...
pub(crate) struct Rig<F: Float> {
    reader: Box<dyn Reading<F>>,
    channels: ChannelCount,
    frame: u64,
}

impl<F: Float> Rig<F> {
    pub(crate) fn new(end: &mut impl Setup<F>, block: usize) -> Self {
        let reader = end.reader(RATE, block).expect("the reader is made");
        Self {
            reader,
            channels: end.channels(),
            frame: 0,
        }
    }

    /// One read of `frames` frames, inside `assert_no_alloc`, which aborts on an allocation or a
    /// free in the call.
    pub(crate) fn run(&mut self, frames: usize) {
        self.block(frames);
    }

    /// One read of `frames` frames; the output of each channel.
    pub(crate) fn block(&mut self, frames: usize) -> Vec<Vec<F>> {
        let mut out = PlanesBuf::<F>::zero(self.channels, Samples::new(frames));
        {
            let mut planes = out.as_planes_mut();
            let at = Frame::new(self.frame);
            assert_no_alloc::assert_no_alloc(|| {
                self.reader
                    .read_into(at, &mut planes)
                    .expect("the read is served");
            });
        }
        self.frame += frames as u64;
        let planes = out.as_planes();
        (0..self.channels.count())
            .map(|channel| planes.plane(channel).to_vec())
            .collect()
    }
}

/// The sinusoid of `cycles` per frame in `window` samples of `signal` from frame `from`, by
/// correlation with a sine and a cosine of it: its amplitude and its phase in radians.
pub(crate) fn tone(signal: &[f64], cycles: f64, from: usize, window: usize) -> (f64, f64) {
    let (mut s, mut c) = (0.0, 0.0);
    for (n, y) in signal[from..from + window].iter().enumerate() {
        let phase = TAU * cycles * (from + n) as f64;
        s += y * phase.sin();
        c += y * phase.cos();
    }
    (2.0 * s.hypot(c) / window as f64, c.atan2(s))
}

/// `frames` mono frames of a ramp counted from `from`: frame `n` is `n` as a float.
pub(crate) fn ramp<F: Float>(from: usize, frames: usize) -> Vec<F> {
    (from..from + frames)
        .map(|n| F::from_f32(n as f32))
        .collect()
}

pub(crate) fn mono<F: Float>(samples: &[F]) -> Interleaved<'_, F> {
    Interleaved::new(samples, ChannelMap::MONO.channels()).unwrap()
}

/// The loop's response to a producer `d` fast, at `theta = w t`: the fill's error in units of
/// `d / w` frames, and the part of `d` that the ratio has reached. It is the model of
/// `FillController`'s documentation: the four roots of `x^2 (1 + x / 10)^2 + 2 x + 1`, with their
/// residues `(1 + x / 10)^2 / q'(x)`.
pub(crate) fn response(theta: f64) -> (f64, f64) {
    // The real roots and their residues.
    let real = [
        (-0.727_559_717_153_345_7, 1.014_992_878_409_242),
        (-13.744_576_237_846_221, -0.008_762_288_534_336_4),
    ];
    let (mut error, mut slope) = (0.0, 0.0);
    for (x, r) in real {
        error += r * f64::exp(x * theta);
        slope += r * x * f64::exp(x * theta);
    }
    // The pair `a +- b j`, with residues `c +- e j`: twice the real part of one.
    let (a, b): (f64, f64) = (-2.763_932_022_500_213_7, 1.536_450_381_560_655_2);
    let (c, e): (f64, f64) = (-0.503_115_294_937_451_1, 0.378_508_468_149_553_86);
    let (sin, cos) = (b * theta).sin_cos();
    let decay = (a * theta).exp();
    error += 2.0 * decay * (c * cos - e * sin);
    slope += 2.0 * decay * ((c * a - e * b) * cos - (e * a + c * b) * sin);
    (error, 1.0 - slope)
}

/// The peak of the error of [`response`], in units of `d / w` frames, and the `w t` it is at.
pub(crate) const PEAK: (f64, f64) = (0.452_1, 0.824);
