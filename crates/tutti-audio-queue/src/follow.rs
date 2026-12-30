//! The reader that follows its writer's clock.

use crate::end::ReadEnd;
use crate::lend::Loan;
use crate::writer::{RingEnd, pop_into};
use crate::{
    ClockRatio, FillController, LoopBandwidth, Position, Positions, QueueError, ReadError,
};
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, Resizable, SincInterpolationParameters,
    SincInterpolationType, WindowFunction,
};
use tutti_buffers::{ChannelCount, Float, PlanesBuf, PlanesMut};
use tutti_rt_metrics::{Counter, CounterWriter, Gauge, GaugeWriter, gauge};
use tutti_units::{Frame, SampleRate, SampleSpan, Samples};

/// The length of the sinc the resampler interpolates with, in taps.
const SINC_LEN: usize = 64;

/// The delay of the [`FollowReader`]'s resampler, 31 frames.
pub const OUTPUT_DELAY: Samples = Samples::new(SINC_LEN / 2 - 1);

/// How far a refused push brings down the set point, or the fill a start waits for.
const GIVE_WAY: Samples = Samples::new(64);

/// What a [`FollowReader`] is doing, read from any thread without waiting.
///
/// Clones read the same queue.
///
/// # Examples
///
/// Before anything has been read:
///
/// ```
/// use tutti_audio_queue::tutti_buffers::ChannelMap;
/// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
/// use tutti_audio_queue::{ClockRatio, queue};
///
/// let (_writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(4096), SampleRate::HZ_48000)?;
/// let readings = end.follow(Samples::new(1024)).readings();
/// assert_eq!(readings.ratio(), ClockRatio::UNITY);
/// assert_eq!(readings.fill(), Samples::ZERO);
/// // The target fill plus the resampler's delay.
/// assert_eq!(readings.lead(), Samples::new(1024 + 31));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct FollowReadings {
    ratio: Gauge<ClockRatio>,
    fill: Gauge<u64>,
    losses: Counter<Samples>,
    lead: Gauge<u64>,
    positions: Positions,
}

impl FollowReadings {
    /// Returns the reader of which written frame was read at which frame.
    ///
    /// It is the same as [`Writer::positions`](crate::Writer::positions).
    ///
    /// # Examples
    ///
    /// See [`Positions`].
    #[must_use]
    pub fn positions(&self) -> Positions {
        self.positions.clone()
    }

    /// Returns the speed the last read took the queue at, 1 before the first.
    ///
    /// Once the loop has found the writer's clock, the distance from 1 is its drift, which
    /// [`ClockRatio::to_ppm`] gives in parts per million.
    ///
    /// # Examples
    ///
    /// See [`FollowReader`](FollowReader#examples).
    #[must_use]
    pub fn ratio(&self) -> ClockRatio {
        self.ratio.get()
    }

    /// Returns the number of frames that were queued when the last read began, zero before the
    /// first.
    ///
    /// In the read where sound starts it is the target, after older frames are dropped.
    ///
    /// # Examples
    ///
    /// See [`FollowReadings`](FollowReadings#examples).
    #[must_use]
    pub fn fill(&self) -> Samples {
        Samples::new(usize::try_from(self.fill.get()).unwrap_or(usize::MAX))
    }

    /// Returns how many frames were given as silence because the queue had run out.
    ///
    /// It counts from the read that ran out until the reader gives sound again, only grows, and is
    /// not reset by reading it. It is the same count as
    /// [`Writer::losses`](crate::Writer::losses).
    ///
    /// # Examples
    ///
    /// See [`FollowReader`](FollowReader#examples).
    #[must_use]
    pub fn losses(&self) -> Samples {
        self.losses.get()
    }

    /// Returns about how far behind the writer the reader's output is, in frames.
    ///
    /// It is the fill the loop keeps plus the resampler's [`OUTPUT_DELAY`]. The distance at the
    /// start of any one read is within one write and one read of it.
    ///
    /// # Examples
    ///
    /// See [`FollowReadings`](FollowReadings#examples).
    #[must_use]
    pub fn lead(&self) -> Samples {
        Samples::new(usize::try_from(self.lead.get()).unwrap_or(usize::MAX))
    }
}

/// The reading end of a queue whose writer runs on a clock of its own.
///
/// It is kept where the reader is made, and makes one each time the reader is set up again.
///
/// # Examples
///
/// See [`FollowReader`](FollowReader#examples).
#[derive(Debug)]
pub struct FollowingEnd<F: Float + rubato::Sample> {
    end: ReadEnd<F>,
    target: Samples,
    bandwidth: LoopBandwidth,
    ratio: Gauge<ClockRatio>,
    fill: Gauge<u64>,
    lead: Gauge<u64>,
}

impl<F: Float + rubato::Sample> FollowingEnd<F> {
    pub(crate) fn new(end: ReadEnd<F>, target: Samples) -> Self {
        // The reader's writers are opened from these each time it is prepared.
        let (_, ratio) = gauge(ClockRatio::UNITY);
        let (_, fill) = gauge(0_u64);
        let (_, lead) = gauge((target + OUTPUT_DELAY).get() as u64);
        Self {
            end,
            target,
            bandwidth: LoopBandwidth::DEFAULT,
            ratio,
            fill,
            lead,
        }
    }

    /// Sets how quickly the speed follows the writer. The default is [`LoopBandwidth::DEFAULT`].
    ///
    /// It holds for the readers prepared from then on.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::tutti_buffers::ChannelMap;
    /// use tutti_audio_queue::tutti_units::{Hz, SampleRate, Samples};
    /// use tutti_audio_queue::{LoopBandwidth, queue};
    ///
    /// let rate = SampleRate::HZ_48000;
    /// let (_writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(8192), rate)?;
    /// let quick = LoopBandwidth::new(Hz::new(0.1)).ok_or("in range")?;
    /// let mut end = end.follow(Samples::new(2048)).with_bandwidth(quick);
    /// assert!(end.prepare(rate, Samples::new(256)).is_ok());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn with_bandwidth(self, bandwidth: LoopBandwidth) -> Self {
        Self { bandwidth, ..self }
    }

    /// Returns what the readers of this end are doing, to read from any thread.
    ///
    /// # Examples
    ///
    /// See [`FollowReadings`].
    #[must_use]
    pub fn readings(&self) -> FollowReadings {
        FollowReadings {
            ratio: self.ratio.clone(),
            fill: self.fill.clone(),
            losses: self.end.losses.clone(),
            lead: self.lead.clone(),
            positions: self.end.positions.clone(),
        }
    }

    /// Makes the reader, for a caller running at `rate` that reads `block` frames at a time. It
    /// allocates.
    ///
    /// A read may be shorter or longer than `block`. A target under what a read of `block` takes
    /// is raised to that. The queue and the readings carry on from the reader before, and the
    /// resampler and the loop are built anew.
    ///
    /// # Errors
    ///
    /// Returns [`QueueError::RateMismatch`] if `rate` is not the rate the queue is written at,
    /// [`QueueError::ZeroBlock`] for a block of no frames, [`QueueError::BlockTooLong`] for one of
    /// more frames than the queue holds, [`QueueError::AlreadyPrepared`] while an earlier reader is
    /// alive, [`QueueError::TooSmall`] if the queue cannot hold the target
    /// and one block's input, and [`QueueError::Resampler`] if the resampler cannot be built.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::tutti_buffers::ChannelMap;
    /// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
    /// use tutti_audio_queue::{QueueError, queue};
    ///
    /// let rate = SampleRate::HZ_48000;
    /// let (_writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(100), rate)?;
    /// let mut end = end.follow(Samples::new(512));
    /// let refused = end.prepare(rate, Samples::new(64));
    /// assert!(matches!(refused, Err(QueueError::TooSmall { .. })));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn prepare(
        &mut self,
        rate: SampleRate,
        block: Samples,
    ) -> Result<FollowReader<F>, QueueError> {
        if rate != self.end.rate {
            return Err(QueueError::RateMismatch {
                queue: self.end.rate,
                reader: rate,
            });
        }
        let block = block.get();
        if block == 0 {
            return Err(QueueError::ZeroBlock);
        }
        // Before the resampler, which allocates by the block.
        if block > self.end.capacity.get() {
            return Err(QueueError::BlockTooLong {
                block: Samples::new(block),
                have: self.end.capacity,
            });
        }
        let channels = self.end.map.channels();
        let width = channels.count();
        // The resampler's ratio is output over input, the inverse of the clock ratio; its band is
        // the clock ratio's, whose end gives the larger relative ratio.
        let resampler = Async::<F>::new_sinc(
            1.0,
            1.0 / ClockRatio::MIN.get(),
            &sinc(),
            block,
            width,
            FixedAsync::Output,
        )
        .map_err(QueueError::Resampler)?;
        let input_max = resampler.input_frames_max();
        // The most a read of a block takes: its frames at the top of the band and the two the
        // resampler's window takes ahead on a first read.
        let block_reads = frames_taken(block);
        let target = self.target.max(block_reads);
        let need = Samples::new(target.get().saturating_add(input_max));
        // A loan that is refused later in this call goes back when it drops.
        let (Some(ring), Some(losses), Some(ratio), Some(fill), Some(mut lead)) = (
            self.end.ring.lend(),
            self.end.losses.reopen(),
            self.ratio.reopen(),
            self.fill.reopen(),
            self.lead.reopen(),
        ) else {
            return Err(QueueError::AlreadyPrepared);
        };
        let capacity = Samples::new(ring.consumer.buffer().capacity() / width.max(1));
        if capacity < need {
            return Err(QueueError::TooSmall {
                need,
                have: capacity,
            });
        }
        lead.set((target + OUTPUT_DELAY).get() as u64);
        let drift = Samples::new((rate.get() * (ClockRatio::MAX.get() - 1.0)).ceil() as usize);
        Ok(FollowReader {
            // What the target had above a read of `block`, and never less than a second of drift.
            room: target.saturating_sub(block_reads).max(drift),
            longest: block_reads,
            refusals_seen: self.end.refusals.get(),
            refusals: self.end.refusals.clone(),
            pinned: false,
            start_limit: None,
            started_with: target,
            ring,
            resampler,
            controller: FillController::new(rate).with_bandwidth(self.bandwidth),
            target,
            block,
            capacity,
            cut_short: 0,
            lead,
            state: State::Filling { lost: false },
            // Set by the start that comes before the first read.
            cursor: Cursor::new(0),
            scratch: PlanesBuf::zero(channels, Samples::new(input_max)),
            channels,
            losses,
            ratio,
            fill,
        })
    }
}

/// The frames of input a read of `frames` frames takes at the most.
fn frames_taken(frames: usize) -> Samples {
    Samples::new(((frames as f64 * ClockRatio::MAX.get()).ceil() as usize).saturating_add(2))
}

/// The sinc the resampler interpolates with.
fn sinc() -> SincInterpolationParameters {
    SincInterpolationParameters {
        sinc_len: SINC_LEN,
        f_cutoff: Some(0.95),
        interpolation: SincInterpolationType::Cubic,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    }
}

/// Whether the reader is giving sound.
#[derive(Clone, Copy, PartialEq)]
enum State {
    /// Silence until the queue has the target.
    Filling {
        /// Whether the silence is of a stream that ran dry, and so is lost.
        lost: bool,
    },
    Playing,
}

/// Where in the input the resampler reads, from one start on.
#[derive(Clone, Copy)]
struct Cursor {
    /// The number of the first accepted frame fed to the resampler since the start.
    first: u64,
    /// The input frame of the last output frame made, counted as `first` is.
    at: f64,
    /// The input frames per output frame it was made at.
    step: f64,
}

impl Cursor {
    /// The cursor of an empty resampler about to be fed from frame `first`: its window is behind
    /// the first frame, so the last frame it made, had it made one, was [`OUTPUT_DELAY`] and one
    /// frame before it.
    fn new(first: u64) -> Self {
        Self {
            first,
            at: first as f64 - (OUTPUT_DELAY.get() + 1) as f64,
            step: 1.0,
        }
    }

    /// Passes over `frames` output frames at a step that moves in equal parts to `step`, as the
    /// resampler's does; gives the offset and the input frame of the first of them that is at or
    /// past `first`. The frames before it are the resampler's window filling after a start, at
    /// most [`OUTPUT_DELAY`] and two of them.
    fn advance(&mut self, frames: usize, step: f64) -> Option<(usize, f64)> {
        let part = (step - self.step) / frames as f64;
        let (from, last) = (self.at, self.step);
        let at = |offset: usize| {
            let n = (offset + 1) as f64;
            from + n * last + part * n * (n + 1.0) / 2.0
        };
        self.at = at(frames - 1);
        self.step = step;
        (0..frames.min(OUTPUT_DELAY.get() + 3))
            .map(|offset| (offset, at(offset)))
            .find(|&(_, input)| input >= self.first as f64)
    }
}

/// Reads a queue whose writer's clock drifts from the reader's, without gaps or repeats.
///
/// Two devices never count samples at quite the same speed, so reading frame for frame between
/// them slowly fills the queue up or runs it out. This reader resamples: it takes the queue very
/// slightly faster or slower, steered by how full it is, so the queue stays near a chosen fill, the
/// *target*.
///
/// It corrects drift only, at most 1000 ppm either way. The writer must write at the reader's
/// nominal sample rate.
///
/// Reading allocates, locks and waits for nothing. Drop it off the audio thread.
///
/// # Choosing the target and capacity
///
/// The target is what protects against gaps. It has to cover three things:
///
/// - the input of the largest read, which is the read's frames and 0.1% and two more;
/// - the largest burst between two reads, all that the writer adds in that time, in however many
///   pushes;
/// - a second of drift, 48 frames at 1000 ppm and 48 kHz.
///
/// Too little gives gaps, and every frame of them is counted in the
/// [losses](FollowReadings::losses). A target smaller than one read takes is raised to that.
///
/// The queue's capacity must hold the target, the resampler's window and one block. A smaller
/// queue is refused with [`QueueError::TooSmall`], which says the size needed. Leave room above the
/// target for one burst.
///
/// # A queue with too little room
///
/// Without that room a writer's push does not fit, and a writer that cannot wait drops it. The
/// queue does not count those frames: they were never in it. The reader sees that a push was
/// refused and asks for less: it starts with less than the target, or, once it has read for a
/// second and is reading as slowly as it can, lowers the fill it keeps. That can end the drops and
/// cannot make room that is not there.
///
/// It goes by refused pushes. A writer that looks at
/// [`remaining_capacity`](crate::Writer::remaining_capacity) first and pushes only what fits is
/// never refused, so the reader cannot tell how full its queue gets: the reader waits for the
/// target and keeps asking for it, reading slowly. Give such a writer the room in the capacity.
///
/// # Reads longer than prepared
///
/// A read longer than the block given to [`prepare`](FollowingEnd::prepare) is made in pieces of
/// that block, with the speed set once for the whole read.
///
/// Prepare for the largest read you make: your target then covers it as it stands.
///
/// A read longer than any before raises the target to what it takes plus the room the target had
/// above a read of `block`, a second of drift at least, and no more than the queue holds. The fill
/// the reader keeps rises by the same, and so does the [lead](FollowReadings::lead): later audio is
/// that much older. The reader goes on without a gap, and fills the queue at the pace of the
/// steering, at most 0.1% of the speed. If the queue has less than this read takes, the reader is
/// silent until it has the new target, as at the start. A read that takes more than the queue holds
/// fails with [`ReadError::TooLong`].
///
/// # Examples
///
/// A writer and a reader that agree on the speed. The samples come out unchanged, the lead later:
///
/// ```
/// use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved, PlanesBuf};
/// use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};
/// use tutti_audio_queue::{ClockRatio, queue};
///
/// let rate = SampleRate::HZ_48000;
/// let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(8192), rate)?;
/// let mut end = end.follow(Samples::new(1024)); // the target
/// let readings = end.readings();
/// let mut reader = end.prepare(rate, Samples::new(64))?;
/// let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(64));
///
/// // A steady level of 0.5: first fill the queue, then write and read block by block.
/// writer.push(Interleaved::mono(&[0.5; 1024]))?;
/// for block in 0..100 {
///     writer.push(Interleaved::mono(&[0.5; 64]))?;
///     reader.read(Frame::new(block * 64), &mut out.as_planes_mut())?;
/// }
///
/// assert_eq!(readings.ratio(), ClockRatio::UNITY);
/// assert_eq!(readings.losses(), Samples::ZERO);
/// assert!((out.as_planes().plane(0)[0] - 0.5).abs() < 0.001);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// A writer whose clock is fast by 500 ppm writes one extra frame every 2000. The reader reads
/// faster to match, so on average the ratio is its drift and nothing is lost:
///
/// ```
/// # use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved, PlanesBuf};
/// # use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};
/// # use tutti_audio_queue::queue;
/// # let rate = SampleRate::HZ_48000;
/// # let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(8192), rate)?;
/// # let mut end = end.follow(Samples::new(1024));
/// # let readings = end.readings();
/// # let mut reader = end.prepare(rate, Samples::new(64))?;
/// # let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(64));
/// // As above, but the writer writes 1.0005 frames for each one read.
/// writer.push(Interleaved::mono(&[0.0; 1024]))?;
/// let (mut written, mut ppm) = (0u64, 0.0);
/// let blocks = 45_000u64; // one minute of blocks of 64 frames at 48 kHz
/// for block in 0..blocks {
///     let due = (block + 1) * 64 * 2001 / 2000;
///     writer.push(Interleaved::mono(&[0.0; 65][..(due - written) as usize]))?;
///     written = due;
///     reader.read(Frame::new(block * 64), &mut out.as_planes_mut())?;
///     // Average the second half, after the loop has found the drift.
///     if block >= blocks / 2 {
///         ppm += readings.ratio().to_ppm() / (blocks / 2) as f64;
///     }
/// }
///
/// assert!((ppm - 500.0).abs() < 50.0, "{ppm}");
/// assert_eq!(readings.losses(), Samples::ZERO);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Starting
///
/// The reader is silent until the queue holds the target, plus one frame the resampler reads
/// ahead. It then drops anything older and gives sound, so it starts exactly the target behind the
/// newest frame. Silence before the first start, and the frames dropped, are not losses.
///
/// It does not wait after a push was refused: it starts with what there is, if that is enough for
/// the read. A writer that neither reaches the target nor is refused is never heard.
///
/// For the first second it reads without steering. The average fill of that second is what it keeps
/// from then on, so the delay stays where the start put it. That average is under the target by
/// about half a burst and half a read.
///
/// # Running out
///
/// When a read finds too few frames, it gives them and then silence. The reader then waits for the
/// target again, as at the start, so a writer that stalls is heard as one gap. Every frame of
/// silence from there to the restart counts as lost. The resampler starts empty, so frames from
/// before and after the gap are not joined.
///
/// What the loop learned about the writer's clock is kept. The gap moves it by about
/// `100 (w T)^4 / 24` for a target of `T` samples and `w` in radians per sample, under 1 ppm at
/// 2048 frames and the default bandwidth.
///
/// If the queue runs out twice within that first second, the next start keeps the target itself
/// and steers at once. That raises the average fill and learns the drift.
///
/// # Steering
///
/// A [`FillController`] does the steering, with the bandwidth set by
/// [`with_bandwidth`](FollowingEnd::with_bandwidth). Its page says how fast it responds and how
/// uneven writes affect the speed. A drift of up to about 810 ppm is followed as it describes.
///
/// The loop reads the fill once at the start of each read. So the output depends a little on how
/// the sound is cut into reads: with equal clocks and the fill on target, every cut gives the same
/// samples, and with a drifting writer two cuts read within a frame of each other.
///
/// A NaN or infinity in the queue passes through the resampler and is gone once its window has
/// moved past.
pub struct FollowReader<F: Float + rubato::Sample> {
    ring: Loan<RingEnd<F>>,
    resampler: Async<F>,
    controller: FillController,
    /// The fill a start waits for.
    target: Samples,
    /// What a longer read keeps above what it takes.
    room: Samples,
    /// The most input frames a read so far can take.
    longest: Samples,
    refusals: Counter<u64>,
    /// The refused pushes as of the last read.
    refusals_seen: u64,
    /// Whether the last read was at the slowest speed there is, so that the queue is not filling
    /// to the set point.
    pinned: bool,
    /// The most a start waits for, once a push was refused before there was a set point.
    start_limit: Option<Samples>,
    /// The fill of the last start.
    started_with: Samples,
    /// The most output frames the resampler makes at once.
    block: usize,
    /// The frames the queue holds when full.
    capacity: Samples,
    /// The starts in a row whose queue ran dry before the controller had a set point.
    cut_short: u8,
    lead: GaugeWriter<u64>,
    /// The input a piece reads: what the queue gave, then silence for what it lacked.
    scratch: PlanesBuf<F>,
    channels: ChannelCount,
    losses: CounterWriter<Samples>,
    ratio: GaugeWriter<ClockRatio>,
    fill: GaugeWriter<u64>,
    state: State,
    cursor: Cursor,
}

impl<F: Float + rubato::Sample> core::fmt::Debug for FollowReader<F> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FollowReader")
            .field("target", &self.target)
            .field("block", &self.block)
            .finish_non_exhaustive()
    }
}

impl<F: Float + rubato::Sample> FollowReader<F> {
    /// Fills `out`, of any length, with the queue at the writer's speed, and silence for what it
    /// lacks.
    ///
    /// `at` is the frame of your own count that the first frame of `out` is, which [`Positions`]
    /// states written frames against.
    ///
    /// # Errors
    ///
    /// Returns [`ReadError::Width`] if `out` has another number of channels than the queue, and
    /// [`ReadError::TooLong`] if a read of this length takes more than the queue holds. `out` is
    /// silenced, and nothing is taken from the queue.
    ///
    /// # Examples
    ///
    /// See [`FollowReader`](FollowReader#examples). A read the queue is too small for:
    ///
    /// ```
    /// use tutti_audio_queue::tutti_buffers::{ChannelMap, PlanesBuf};
    /// use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};
    /// use tutti_audio_queue::{ReadError, queue};
    ///
    /// let rate = SampleRate::HZ_48000;
    /// let (_writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(2048), rate)?;
    /// let mut reader = end.follow(Samples::new(512)).prepare(rate, Samples::new(64))?;
    /// let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(4096));
    /// let refused = reader.read(Frame::new(0), &mut out.as_planes_mut());
    /// assert!(matches!(refused, Err(ReadError::TooLong { .. })));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn read(&mut self, at: Frame, out: &mut PlanesMut<'_, F>) -> Result<(), ReadError> {
        if out.channels() != self.channels {
            out.silence();
            return Err(ReadError::Width {
                queue: self.channels,
                given: out.channels(),
            });
        }
        let frames = out.frames().get();
        if frames == 0 {
            return Ok(());
        }
        if let Err(error) = self.raise_target(frames) {
            out.silence();
            return Err(error);
        }
        let width = self.channels.count();
        let refusals = self.refusals.get();
        let refused = refusals != self.refusals_seen;
        self.refusals_seen = refusals;
        if refused {
            self.give_way();
        }
        let mut in_ring = self.ring.consumer.slots() / width.max(1);
        let mut fill = in_ring;
        if let State::Filling { lost } = self.state {
            let Some(kept) = self.start(in_ring, frames, refused) else {
                self.fill.set(in_ring as u64);
                if lost {
                    self.losses.add(Samples::new(frames));
                }
                out.silence();
                return Ok(());
            };
            fill = kept;
            in_ring = self.ring.consumer.slots() / width.max(1);
        }
        self.fill.set(fill as u64);
        let averaging = self.controller.set_point().is_none();
        let ratio = self
            .controller
            .observe(Samples::new(fill), Samples::new(frames));
        self.ratio.set(ratio);
        self.pinned = !averaging && ratio == ClockRatio::MIN;
        if averaging && let Some(set_point) = self.controller.set_point() {
            self.cut_short = 0;
            self.start_limit = None;
            self.lead.set((set_point + OUTPUT_DELAY).get() as u64);
        }
        let mut done = 0;
        while done < frames {
            let piece = self.block.min(frames - done);
            let mut out_piece = out.slice_mut(done..done + piece);
            // The resampler's ratio is output frames per input frame; a ratio in the band is in
            // its own, so the calls below cannot refuse, and a refusal gives silence.
            let steered = self.resampler.set_chunk_size(piece).is_ok()
                && self
                    .resampler
                    .set_resample_ratio(1.0 / ratio.get(), true)
                    .is_ok();
            let need = self.resampler.input_frames_next();
            if !steered || need > self.scratch.frames().get() {
                out_piece.silence();
                done += piece;
                continue;
            }
            let ready = in_ring.min(need);
            let mut input = self.scratch.as_planes_mut();
            pop_into(&mut self.ring.consumer, &mut input, 0, ready);
            self.ring.taken += ready as u64;
            in_ring -= ready;
            for channel in 0..width {
                input.plane_mut(channel)[ready..need].fill(F::SILENCE);
            }
            if ready < need {
                self.losses.add(Samples::new(need - ready));
            }
            if self
                .resampler
                .process_into_buffer(&self.scratch.as_planes(), &mut out_piece, None)
                .is_err()
            {
                out_piece.silence();
            } else if let Some((offset, input)) = self.cursor.advance(piece, ratio.get()) {
                self.ring.position.set(Position {
                    output: at + Samples::new(done + offset),
                    input: SampleSpan::clamped(input),
                    ratio,
                    first_input: SampleSpan::clamped(self.cursor.first as f64),
                    end_input: None,
                });
            }
            done += piece;
            if ready < need {
                // The queue is dry: the next start is from an empty window.
                self.end_position();
                self.resampler.reset();
                if self.controller.set_point().is_none() {
                    self.cut_short = self.cut_short.saturating_add(1);
                }
                self.state = State::Filling { lost: true };
                if done < frames {
                    out.slice_mut(done..frames).silence();
                    self.losses.add(Samples::new(frames - done));
                }
                break;
            }
        }
        Ok(())
    }

    /// Raises the target for a read of `frames` longer than any before: what that read takes, and
    /// the room above it. The set point rises with the target. A reader that is playing goes on,
    /// unless the queue has less than this read takes: then it starts again at the new target.
    fn raise_target(&mut self, frames: usize) -> Result<(), ReadError> {
        let takes = frames_taken(frames);
        if takes <= self.longest {
            return Ok(());
        }
        if takes > self.capacity {
            return Err(ReadError::TooLong {
                need: takes,
                have: self.capacity,
            });
        }
        self.longest = takes;
        // One under the capacity: a start waits for a frame more than the target.
        let most = self.capacity.saturating_sub(Samples::new(1));
        let target = Samples::new(takes.get().saturating_add(self.room.get())).min(most);
        if target <= self.target {
            return Ok(());
        }
        let by = target.saturating_sub(self.target);
        self.target = target;
        self.cut_short = 0;
        self.start_limit = None;
        let in_ring = self.ring.consumer.slots() / self.channels.count().max(1);
        if self.state == State::Playing && in_ring < takes.get() {
            self.end_position();
            self.resampler.reset();
            self.state = State::Filling { lost: true };
        } else {
            self.controller.raise(by);
        }
        let lead = self.controller.set_point().unwrap_or(target);
        self.lead.set((lead + OUTPUT_DELAY).get() as u64);
        Ok(())
    }

    /// A push found no room. With a set point, that comes down if the reader is reading as slowly
    /// as it can, so the queue does not get as full as it is after; not otherwise, so that one
    /// stall of the reader, which also fills the queue, costs nothing. Before there is a set point,
    /// the next start waits for less.
    fn give_way(&mut self) {
        if self.controller.set_point().is_none() {
            let from = self.started_with.min(self.target);
            let limit = from.saturating_sub(GIVE_WAY).max(self.longest);
            self.start_limit = Some(self.start_limit.map_or(limit, |had| had.min(limit)));
        } else if self.state == State::Playing && self.pinned {
            self.controller.give_way(GIVE_WAY, self.longest);
            if let Some(set_point) = self.controller.set_point() {
                self.lead.set((set_point + OUTPUT_DELAY).get() as u64);
            }
        }
    }

    /// Says that nothing after the last frame made is read without a gap. What the resampler still
    /// has then is never given.
    fn end_position(&mut self) {
        let end = (self.cursor.at + self.cursor.step).min(self.ring.taken as f64);
        self.ring.position.end_at(SampleSpan::clamped(end));
    }

    /// Starts to give sound when the queue of `in_ring` frames has the target and the frame the
    /// resampler's window takes ahead on its first read. After a refused push the writer is not
    /// waited for: what this read of `frames` takes is enough. Drops the frames older than the
    /// target and gives the fill the loop reads. `None` while the queue has too little.
    fn start(&mut self, in_ring: usize, frames: usize, refused: bool) -> Option<usize> {
        let most = self.start_limit.unwrap_or(self.target).min(self.target);
        let full = in_ring > most.get();
        if !full && !(refused && in_ring > frames_taken(frames).min(most).get()) {
            return None;
        }
        let keep = Samples::new(in_ring.saturating_sub(1)).min(most);
        let older = in_ring.saturating_sub(keep.get() + 1);
        if let Ok(chunk) = self.ring.consumer.read_chunk(older * self.channels.count()) {
            chunk.commit_all();
            self.ring.taken += older as u64;
        }
        self.cursor = Cursor::new(self.ring.taken);
        if self.cut_short >= 2 && self.start_limit.is_none() {
            self.controller.hold(keep);
        } else {
            self.controller.restart();
        }
        self.started_with = keep;
        self.lead.set((keep + OUTPUT_DELAY).get() as u64);
        self.state = State::Playing;
        Some(keep.get())
    }
}

/// The caller can go on without a reader, and nobody knows for how long.
impl<F: Float + rubato::Sample> Drop for FollowReader<F> {
    fn drop(&mut self) {
        self.end_position();
    }
}
