//! The reader that gives the queue as it was written.

use crate::end::ReadEnd;
use crate::lend::Loan;
use crate::writer::{RingEnd, pop_into};
use crate::{ClockRatio, Position, QueueError, ReadError};
use tutti_buffers::{ChannelCount, Float, PlanesMut};
use tutti_rt_metrics::CounterWriter;
use tutti_units::{Frame, SampleRate, SampleSpan, Samples};

/// The reading end of a queue whose reader is on the writer's clock.
///
/// It is kept where the reader is made, and makes one each time the reader is set up again.
///
/// # Examples
///
/// ```
/// use tutti_audio_queue::tutti_buffers::ChannelMap;
/// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
/// use tutti_audio_queue::{QueueError, queue};
///
/// let rate = SampleRate::HZ_48000;
/// let (_writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(64), rate)?;
/// let mut end = end.exact();
///
/// let reader = end.prepare(rate)?;
/// assert_eq!(end.prepare(rate).err(), Some(QueueError::AlreadyPrepared));
/// drop(reader);
/// assert!(end.prepare(rate).is_ok());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct ExactEnd<F: Float> {
    end: ReadEnd<F>,
}

impl<F: Float> ExactEnd<F> {
    pub(crate) fn new(end: ReadEnd<F>) -> Self {
        Self { end }
    }

    /// Makes the reader, for a caller running at `rate`. It allocates.
    ///
    /// What is in the queue, the count of losses and the positions carry on from the reader
    /// before.
    ///
    /// # Errors
    ///
    /// Returns [`QueueError::RateMismatch`] if `rate` is not the rate the queue is written at,
    /// and [`QueueError::AlreadyPrepared`] while an earlier reader is alive.
    ///
    /// # Examples
    ///
    /// See [`ExactEnd`](ExactEnd#examples).
    pub fn prepare(&mut self, rate: SampleRate) -> Result<ExactReader<F>, QueueError> {
        if rate != self.end.rate {
            return Err(QueueError::RateMismatch {
                queue: self.end.rate,
                reader: rate,
            });
        }
        // A loan that is refused later in this call goes back when it drops.
        let (Some(ring), Some(losses)) = (self.end.ring.lend(), self.end.losses.reopen()) else {
            return Err(QueueError::AlreadyPrepared);
        };
        Ok(ExactReader {
            ring,
            first_input: None,
            losses,
            channels: self.end.map.channels(),
        })
    }
}

/// Reads the frames a [`Writer`](crate::Writer) wrote, exactly as written.
///
/// No gain or rate change is applied, and no sample is dropped or repeated. When the queue has too
/// few frames for a read, the rest of it is silence, and [`Writer::losses`](crate::Writer::losses)
/// counts the missing frames.
///
/// A longer queue rides out longer pauses of the writer. It adds no delay on its own: what is in it
/// when a read starts is given in that read.
///
/// Reading allocates, locks and waits for nothing. Drop it off the audio thread.
///
/// # Examples
///
/// ```
/// use tutti_audio_queue::queue;
/// use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved, PlanesBuf};
/// use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};
///
/// let rate = SampleRate::HZ_48000;
/// let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(64), rate)?;
/// let mut reader = end.exact().prepare(rate)?;
///
/// writer.push(Interleaved::mono(&[0.25, 0.5, -0.5]))?;
/// let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(4));
/// reader.read(Frame::new(0), &mut out.as_planes_mut())?;
///
/// // The queue had three, so the last one is silence.
/// assert_eq!(out.as_planes().plane(0), [0.25, 0.5, -0.5, 0.0]);
/// assert_eq!(writer.losses(), Samples::new(1));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct ExactReader<F: Float> {
    ring: Loan<RingEnd<F>>,
    /// The first frame read since the queue ran out, `None` while it is empty.
    first_input: Option<SampleSpan>,
    losses: CounterWriter<Samples>,
    channels: ChannelCount,
}

impl<F: Float> ExactReader<F> {
    /// Fills `out` with the next frames of the queue, and silence for those it lacks.
    ///
    /// `at` is the frame of your own count that the first frame of `out` is, which
    /// [`Positions`](crate::Positions) states written frames against.
    ///
    /// # Errors
    ///
    /// Returns [`ReadError::Width`] if `out` has another number of channels than the queue. `out`
    /// is silenced, and nothing is taken from the queue.
    ///
    /// # Examples
    ///
    /// See [`ExactReader`](ExactReader#examples) and [`ReadError`].
    pub fn read(&mut self, at: Frame, out: &mut PlanesMut<'_, F>) -> Result<(), ReadError> {
        if out.channels() != self.channels {
            out.silence();
            return Err(ReadError::Width {
                queue: self.channels,
                given: out.channels(),
            });
        }
        let frames = out.frames().get();
        let ring = &mut *self.ring;
        let width = self.channels.count();
        let ready = (ring.consumer.slots() / width.max(1)).min(frames);
        pop_into(&mut ring.consumer, out, 0, ready);
        if ready > 0 {
            let input = SampleSpan::clamped(ring.taken as f64);
            ring.position.set(Position {
                output: at,
                input,
                ratio: ClockRatio::UNITY,
                first_input: *self.first_input.get_or_insert(input),
                end_input: None,
            });
            ring.taken += ready as u64;
        }
        if ready < frames {
            ring.end_position();
            self.first_input = None;
            for channel in 0..width {
                out.plane_mut(channel)[ready..frames].fill(F::SILENCE);
            }
            self.losses.add(Samples::new(frames - ready));
        }
        Ok(())
    }
}

/// The caller can go on without a reader, and nobody knows for how long.
impl<F: Float> Drop for ExactReader<F> {
    fn drop(&mut self) {
        self.ring.end_position();
    }
}
