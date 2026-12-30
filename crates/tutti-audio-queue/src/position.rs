//! Which written frame a reader read at which of its own frames.

use crate::ClockRatio;
use bytemuck::{Pod, Zeroable};
use tutti_rt_seqlock::{SeqLockReader, SeqLockWriter};
use tutti_units::{Frame, SampleSpan};

/// One point of the match between what was written and what was read: at the reader's frame
/// `output` it gave the written frame `input`.
///
/// # Carrying it to another frame
///
/// At output frame `output + n` the reader gives input `input + n * ratio`, and
/// [`output_at`](Self::output_at) finds the output frame of an input frame that way. A
/// [`FollowReader`](crate::FollowReader) changes its ratio once a read, so the answer drifts
/// by at most 2000 ppm of `n`. Take the newest point and carry it as little as possible.
///
/// It holds from [`first_input`](Self::first_input) to [`end_input`](Self::end_input), between two
/// gaps in the sound. Nothing carries across a gap, or across a jump of the frames the reader is
/// given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    /// The reader's frame: the one `read` was given, and as many after it as the point is into
    /// the read.
    pub output: Frame,
    /// The input frame read there, counting the frames the writer accepted from 0.
    ///
    /// Frames dropped at a start are counted, and pushes that failed are not. It has a fraction
    /// where the reader resamples, and the resampler's delay is already taken in.
    pub input: SampleSpan,
    /// The input frames per output frame from there on: 1 for an exact reader.
    pub ratio: ClockRatio,
    /// The first input frame read since the last gap, or since the start.
    pub first_input: SampleSpan,
    /// The first input frame that is not read without a gap any more: the queue ran out, or the
    /// reader was dropped. `None` while the reader goes on.
    ///
    /// A [`FollowReader`](crate::FollowReader) needs the frames after one to give it, so it
    /// ends about 30 frames before the last one it took.
    pub end_input: Option<SampleSpan>,
}

impl Position {
    /// Returns the output frame at which the reader gives input frame `input`, to the nearest
    /// frame.
    ///
    /// For a frame that is not read yet it is a guess, which holds if the queue does not run out
    /// before.
    ///
    /// Returns `None` for a frame on the other side of a gap, because its distance is not known,
    /// and for one before the reader's frame 0. The last frame before a gap can be rounded to the
    /// first silent one.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::queue;
    /// use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved, PlanesBuf};
    /// use tutti_audio_queue::tutti_units::{Frame, SampleRate, SampleSpan, Samples};
    ///
    /// let rate = SampleRate::HZ_48000;
    /// let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(1024), rate)?;
    /// let mut reader = end.exact().prepare(rate)?;
    /// writer.push(Interleaved::mono(&[0.0; 100]))?;
    ///
    /// let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(64));
    /// reader.read(Frame::new(500), &mut out.as_planes_mut())?; // the read at frame 500
    ///
    /// let point = writer.positions().latest().ok_or("a frame was read")?;
    /// assert_eq!(point.output_at(SampleSpan::clamped(40.0)), Some(Frame::new(540)));
    ///
    /// reader.read(Frame::new(564), &mut out.as_planes_mut())?; // only 36 frames are left
    /// let point = writer.positions().latest().ok_or("a frame was read")?;
    /// assert_eq!(point.output_at(SampleSpan::clamped(99.0)), Some(Frame::new(599)));
    /// assert_eq!(point.output_at(SampleSpan::clamped(100.0)), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn output_at(&self, input: SampleSpan) -> Option<Frame> {
        let is_past_end = self.end_input.is_some_and(|end| input >= end);
        if input < self.first_input || is_past_end {
            return None;
        }
        let distance = (input.get() - self.input.get()) / self.ratio.get();
        let output = self.output.get() as f64 + distance;
        (output >= 0.0).then(|| Frame::new(output.round() as u64))
    }
}

/// Reads the latest [`Position`] of a queue from any thread. Clones read the same queue.
///
/// # Examples
///
/// ```
/// use tutti_audio_queue::queue;
/// use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved, PlanesBuf};
/// use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};
///
/// let rate = SampleRate::HZ_48000;
/// let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(1024), rate)?;
/// let positions = writer.positions();
/// assert!(positions.latest().is_none()); // nothing read yet
///
/// let mut reader = end.exact().prepare(rate)?;
/// writer.push(Interleaved::mono(&[0.0; 64]))?;
/// let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(64));
/// reader.read(Frame::new(500), &mut out.as_planes_mut())?;
///
/// let point = positions.latest().ok_or("a frame was read")?;
/// assert_eq!(point.output, Frame::new(500));
/// assert_eq!(point.input.get(), 0.0); // the first frame written
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct Positions {
    cell: SeqLockReader<Raw>,
}

impl Positions {
    /// Returns the point of the last read that gave a frame, or `None` before there is one.
    ///
    /// It does not wait. In the rare case that the reader is writing every time it tries (64
    /// times), it gives `None` and a later call succeeds. After the sound ended, it keeps the point
    /// from before the gap until the reader gives sound again, with the
    /// [end](Position::end_input) set.
    ///
    /// # Examples
    ///
    /// See [`Positions`](Positions#examples).
    #[must_use]
    pub fn latest(&self) -> Option<Position> {
        let raw = self.cell.read()?;
        Some(Position {
            output: Frame::new(raw.output),
            input: SampleSpan::clamped(raw.input),
            ratio: ClockRatio::clamped(raw.ratio),
            first_input: SampleSpan::clamped(raw.first_input),
            end_input: (raw.end_input != NO_END).then(|| SampleSpan::clamped(raw.end_input)),
        })
    }
}

impl core::fmt::Debug for Positions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Positions").field(&self.latest()).finish()
    }
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct Raw {
    output: u64,
    input: f64,
    ratio: f64,
    first_input: f64,
    end_input: f64,
}

/// The end while the reader goes on. No input frame is negative.
const NO_END: f64 = -1.0;

/// The one writer of an [`Positions`]' cell, on the audio thread.
pub(crate) struct PositionWriter {
    cell: SeqLockWriter<Raw>,
}

impl PositionWriter {
    /// Replaces the pair. Does not allocate, free, lock or wait.
    pub(crate) fn set(&mut self, position: Position) {
        self.cell.write(Raw {
            output: position.output.get(),
            input: position.input.get(),
            ratio: position.ratio.get(),
            first_input: position.first_input.get(),
            end_input: position.end_input.map_or(NO_END, SampleSpan::get),
        });
    }

    /// Says that nothing from input frame `end` on is played without a gap, unless an end is set
    /// already. Does not allocate, free, lock or wait.
    pub(crate) fn end_at(&mut self, end: SampleSpan) {
        if let Some(latest) = self.cell.last().filter(|latest| latest.end_input == NO_END) {
            let end_input = end.get();
            self.cell.write(Raw {
                end_input,
                ..latest
            });
        }
    }
}

/// A cell with no pair yet: its writer and a reader.
pub(crate) fn positions() -> (PositionWriter, Positions) {
    let cell = SeqLockWriter::new();
    let reader = Positions {
        cell: cell.reader(),
    };
    (PositionWriter { cell }, reader)
}
