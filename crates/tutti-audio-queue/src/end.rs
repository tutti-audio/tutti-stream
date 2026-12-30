//! A queue as it is made: the writer, and the reading end before a reader is chosen.

use crate::lend::Lender;
use crate::writer::{RingEnd, Writer, ring};
use crate::{ExactEnd, FollowingEnd, Positions, QueueError};
use tutti_buffers::{ChannelMap, Float};
use tutti_rt_metrics::{Counter, counter};
use tutti_units::{SampleRate, Samples};

/// Creates a queue for the channels of `map`: its writer and its reading end.
///
/// The queue holds `capacity` frames. `rate` is the sample rate it is written at, and its reader
/// runs at the same. This allocates, and like any allocation it aborts the process if there is not
/// the memory.
///
/// # Errors
///
/// Returns [`QueueError::TooLarge`] for a queue of more bytes than memory can address.
///
/// # Examples
///
/// See the [crate page](crate#quick-start).
///
/// ```
/// use tutti_audio_queue::queue;
/// use tutti_audio_queue::tutti_buffers::ChannelMap;
/// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
///
/// let (writer, _end) =
///     queue::<f32>(ChannelMap::STEREO, Samples::new(4096), SampleRate::HZ_48000)?;
/// assert_eq!(writer.remaining_capacity(), Samples::new(4096));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn queue<F: Float>(
    map: ChannelMap,
    capacity: Samples,
    rate: SampleRate,
) -> Result<(Writer<F>, ReadEnd<F>), QueueError> {
    let bytes = capacity
        .get()
        .checked_mul(map.channels().count())
        .and_then(|samples| samples.checked_mul(size_of::<F>()));
    if bytes.is_none_or(|bytes| bytes > isize::MAX as usize) {
        return Err(QueueError::TooLarge { capacity });
    }
    // The reader's writer of the count is opened from this each time a reader is prepared.
    let (losses, reading) = counter::<Samples>();
    drop(losses);
    let (refused, refusals) = counter::<u64>();
    let (writer, ring) = ring(map, capacity, rate, reading.clone(), refused);
    let end = ReadEnd {
        map,
        rate,
        capacity,
        positions: writer.positions(),
        ring: Lender::new(ring),
        losses: reading,
        refusals,
    };
    Ok((writer, end))
}

/// The reading end of a queue, before it is said how it is read.
///
/// Call [`exact`](Self::exact) if the reader is on the writer's clock, and
/// [`follow`](Self::follow) if it is not.
///
/// # Examples
///
/// See the [crate page](crate#which-reader).
#[derive(Debug)]
pub struct ReadEnd<F: Float> {
    pub(crate) map: ChannelMap,
    pub(crate) rate: SampleRate,
    /// The frames the queue holds.
    pub(crate) capacity: Samples,
    pub(crate) positions: Positions,
    pub(crate) ring: Lender<RingEnd<F>>,
    pub(crate) losses: Counter<Samples>,
    /// The writer's pushes that found no room.
    pub(crate) refusals: Counter<u64>,
}

impl<F: Float> ReadEnd<F> {
    /// Reads the queue frame for frame, as written.
    ///
    /// Take it when the writer keeps pace with the reader: it waits while the queue is full, or
    /// the same sound card times both.
    ///
    /// # Examples
    ///
    /// See [`ExactReader`](crate::ExactReader#examples).
    #[must_use]
    pub fn exact(self) -> ExactEnd<F> {
        ExactEnd::new(self)
    }

    /// Follows the writer's clock, keeping `target` frames waiting.
    ///
    /// Take it when the writer runs on a clock of its own, such as a second sound card. The target
    /// has to cover the largest read's input, the largest burst between two reads and a second of
    /// drift; too little gives gaps, which are counted. See
    /// [`FollowReader`](crate::FollowReader#choosing-the-target-and-capacity).
    ///
    /// # Examples
    ///
    /// See [`FollowReader`](crate::FollowReader#examples).
    #[must_use]
    pub fn follow(self, target: Samples) -> FollowingEnd<F>
    where
        F: rubato::Sample,
    {
        FollowingEnd::new(self, target)
    }
}
