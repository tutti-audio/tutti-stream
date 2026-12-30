//! The ring between the two ends, and the writer.

use crate::pace::{Pace, PaceWriter, pace};
use crate::position::{PositionWriter, positions};
use crate::{Positions, PushError, WidthMismatch};
use rtrb::{Consumer, Producer, RingBuffer};
use tutti_buffers::{ChannelCount, ChannelMap, Float, Interleaved, Planes, PlanesMut};
use tutti_rt_metrics::Counter;
use tutti_units::{SampleRate, SampleSpan, Samples};

/// The writing end of a queue.
///
/// It writes whole frames (a *frame* is one sample of each channel), and it never waits or
/// allocates. It can move to another thread, and one thread writes at a time.
///
/// # Examples
///
/// ```
/// use tutti_audio_queue::queue;
/// use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved};
/// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
///
/// let (mut writer, _end) = queue::<f32>(ChannelMap::MONO, Samples::new(8), SampleRate::HZ_48000)?;
/// writer.push(Interleaved::mono(&[0.1, 0.2]))?;
/// assert_eq!(writer.accepted(), 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Writer<F: Float> {
    producer: Producer<F>,
    map: ChannelMap,
    rate: SampleRate,
    capacity: Samples,
    losses: Counter<Samples>,
    positions: Positions,
    /// The frames the pushes so far wrote.
    accepted: u64,
    /// The sizes it pushes, told to a following reader.
    pace: PaceWriter,
}

impl<F: Float> Writer<F> {
    /// Returns the channels a frame must have.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::queue;
    /// use tutti_audio_queue::tutti_buffers::ChannelMap;
    /// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
    ///
    /// let (writer, _end) =
    ///     queue::<f32>(ChannelMap::STEREO, Samples::new(8), SampleRate::HZ_48000)?;
    /// assert_eq!(writer.map(), ChannelMap::STEREO);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn map(&self) -> ChannelMap {
        self.map
    }

    /// Returns the sample rate the queue is written at, which is the reader's too.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::queue;
    /// use tutti_audio_queue::tutti_buffers::ChannelMap;
    /// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
    ///
    /// let (writer, _end) = queue::<f32>(ChannelMap::MONO, Samples::new(8), SampleRate::HZ_44100)?;
    /// assert_eq!(writer.sample_rate(), SampleRate::HZ_44100);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    /// Returns the number of frames the queue holds when full.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::queue;
    /// use tutti_audio_queue::tutti_buffers::ChannelMap;
    /// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
    ///
    /// let (writer, _end) = queue::<f32>(ChannelMap::MONO, Samples::new(8), SampleRate::HZ_48000)?;
    /// assert_eq!(writer.capacity(), Samples::new(8));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn capacity(&self) -> Samples {
        self.capacity
    }

    /// `Err` when a view of `view` channels is not as wide as the queue's map.
    fn check_width<T>(&self, view: ChannelCount) -> Result<(), PushError<T>> {
        let queue = self.map.channels();
        if view == queue {
            Ok(())
        } else {
            Err(PushError::Width(WidthMismatch { queue, view }))
        }
    }

    /// Returns the number of frames there is room for now.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::queue;
    /// use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved};
    /// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
    ///
    /// let (mut writer, _end) =
    ///     queue::<f32>(ChannelMap::MONO, Samples::new(8), SampleRate::HZ_48000)?;
    /// writer.push(Interleaved::mono(&[0.0; 6]))?;
    /// assert_eq!(writer.remaining_capacity(), Samples::new(2));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn remaining_capacity(&self) -> Samples {
        Samples::new(self.producer.slots() / self.map.channels().count().max(1))
    }

    /// Returns how many frames the reader gave as silence because the queue had run out.
    ///
    /// The count only grows, and is not reset by reading it.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::queue;
    /// use tutti_audio_queue::tutti_buffers::{ChannelMap, PlanesBuf};
    /// use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};
    ///
    /// let rate = SampleRate::HZ_48000;
    /// let (writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(8), rate)?;
    /// let mut reader = end.exact().prepare(rate)?;
    /// let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(16));
    /// reader.read(Frame::new(0), &mut out.as_planes_mut())?;
    /// assert_eq!(writer.losses(), Samples::new(16));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn losses(&self) -> Samples {
        self.losses.get()
    }

    /// Returns the number of frames written so far.
    ///
    /// This is also the number the next frame written gets, counting from 0, which
    /// [`Position::input`](crate::Position::input) refers to.
    ///
    /// # Examples
    ///
    /// See [`Writer`](Writer#examples).
    #[must_use]
    pub const fn accepted(&self) -> u64 {
        self.accepted
    }

    /// Returns a reader of which written frame was read at which frame.
    ///
    /// # Examples
    ///
    /// See [`Positions`].
    #[must_use]
    pub fn positions(&self) -> Positions {
        self.positions.clone()
    }

    /// Notes a push of `count` frames that found no room, unless no room would ever do.
    fn refuse(&mut self, count: usize) {
        if count <= self.capacity.get() {
            self.pace.refuse(count as u64);
        }
    }

    /// Writes `frames` to the queue, all of them or none.
    ///
    /// The samples are *interleaved*: left, right, left, right.
    ///
    /// # Errors
    ///
    /// Returns [`PushError::Full`] with `frames` if there is not room for all of them,
    /// [`PushError::Disconnected`] with `frames` if the reading end has been dropped, and
    /// [`PushError::Width`] if `frames` has another number of channels than [`map`](Self::map).
    /// Nothing is written then, and nothing counts as lost. A refusal as `Full` tells a
    /// [following reader](crate::FollowReader#starting) that the queue can get no fuller before it
    /// is read.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::queue;
    /// use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved};
    /// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
    ///
    /// let (mut writer, _end) =
    ///     queue::<f32>(ChannelMap::STEREO, Samples::new(1024), SampleRate::HZ_48000)?;
    /// // Two stereo frames.
    /// let frames = Interleaved::new(&[0.1, -0.1, 0.2, -0.2], ChannelMap::STEREO.channels())?;
    /// writer.push(frames)?;
    /// assert_eq!(writer.accepted(), 2);
    /// assert_eq!(writer.remaining_capacity(), Samples::new(1022));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn push<'a>(
        &mut self,
        frames: Interleaved<'a, F>,
    ) -> Result<(), PushError<Interleaved<'a, F>>> {
        self.check_width(frames.channels())?;
        if self.producer.is_abandoned() {
            return Err(PushError::Disconnected(frames));
        }
        let samples = frames.samples();
        let count = samples.len() / self.map.channels().count().max(1);
        let is_empty = self.remaining_capacity() == self.capacity;
        let Ok(mut chunk) = self.producer.write_chunk(samples.len()) else {
            self.refuse(count);
            return Err(PushError::Full(frames));
        };
        if count > 0 {
            self.pace.accept(count as u64, is_empty);
        }
        let (head, tail) = chunk.as_mut_slices();
        let (first, rest) = samples.split_at(head.len());
        head.copy_from_slice(first);
        tail.copy_from_slice(rest);
        chunk.commit_all();
        self.accepted += count as u64;
        Ok(())
    }

    /// Writes `frames`, stored one channel after another (*planar*), to the queue.
    ///
    /// It is otherwise [`push`](Self::push).
    ///
    /// # Errors
    ///
    /// As [`push`](Self::push).
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_queue::queue;
    /// use tutti_audio_queue::tutti_buffers::{ChannelMap, Planes};
    /// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
    ///
    /// let (mut writer, _end) =
    ///     queue::<f32>(ChannelMap::MONO, Samples::new(1024), SampleRate::HZ_48000)?;
    /// writer.push_planes(Planes::mono(&[0.1, 0.2]))?;
    /// assert_eq!(writer.accepted(), 2);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn push_planes<'a>(
        &mut self,
        frames: Planes<'a, F>,
    ) -> Result<(), PushError<Planes<'a, F>>> {
        self.check_width(frames.channels())?;
        if self.producer.is_abandoned() {
            return Err(PushError::Disconnected(frames));
        }
        let width = self.map.channels().count();
        let count = frames.frames().get();
        let is_empty = self.remaining_capacity() == self.capacity;
        let Ok(mut chunk) = self.producer.write_chunk(count * width) else {
            self.refuse(count);
            return Err(PushError::Full(frames));
        };
        if count > 0 {
            self.pace.accept(count as u64, is_empty);
        }
        let (head, tail) = chunk.as_mut_slices();
        let mut places = head.iter_mut().chain(tail.iter_mut());
        for frame in 0..count {
            for channel in 0..width {
                if let Some(place) = places.next() {
                    *place = frames.plane(channel)[frame];
                }
            }
        }
        chunk.commit_all();
        self.accepted += count as u64;
        Ok(())
    }
}

/// The reading end of the ring, and what goes on with it from one reader to the next.
pub(crate) struct RingEnd<F> {
    pub(crate) consumer: Consumer<F>,
    /// The accepted frames read out of the ring, given or dropped: the number of the frame at its
    /// front, from 0.
    pub(crate) taken: u64,
    pub(crate) position: PositionWriter,
}

impl<F: Float> RingEnd<F> {
    /// Says that the frames after those taken so far are not read without a gap.
    pub(crate) fn end_position(&mut self) {
        self.position.end_at(SampleSpan::clamped(self.taken as f64));
    }
}

impl<F> core::fmt::Debug for RingEnd<F> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RingEnd")
            .field("taken", &self.taken)
            .finish_non_exhaustive()
    }
}

/// A ring of `capacity` frames of `map`, the writing end wrapped as a [`Writer`] and the reading
/// end.
pub(crate) fn ring<F: Float>(
    map: ChannelMap,
    capacity: Samples,
    rate: SampleRate,
    losses: Counter<Samples>,
) -> (Writer<F>, RingEnd<F>, Pace) {
    let (producer, consumer) =
        RingBuffer::new(capacity.get().saturating_mul(map.channels().count()));
    let (position, reader) = positions();
    let (pace_writer, pace_reader) = pace();
    let writer = Writer {
        producer,
        map,
        rate,
        capacity,
        losses,
        positions: reader,
        accepted: 0,
        pace: pace_writer,
    };
    let end = RingEnd {
        consumer,
        taken: 0,
        position,
    };
    (writer, end, pace_reader)
}

/// Moves `frames` frames from the front of `consumer` to the planes of `out` from frame `start`.
/// The ring holds whole frames, and the caller has checked that it holds `frames` of them.
pub(crate) fn pop_into<F: Float>(
    consumer: &mut Consumer<F>,
    out: &mut PlanesMut<'_, F>,
    start: usize,
    frames: usize,
) {
    let width = out.channels().count();
    let Ok(chunk) = consumer.read_chunk(frames * width) else {
        return;
    };
    let (head, tail) = chunk.as_slices();
    let mut samples = head.iter().chain(tail.iter());
    for frame in start..start + frames {
        for channel in 0..width {
            if let Some(&sample) = samples.next() {
                out.plane_mut(channel)[frame] = sample;
            }
        }
    }
    chunk.commit_all();
}
