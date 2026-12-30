//! The errors of the queue.

use core::fmt;
use tutti_buffers::ChannelCount;
use tutti_units::{SampleRate, Samples};

/// Why a queue, or a reader of one, could not be made.
///
/// # Examples
///
/// ```
/// use tutti_audio_queue::tutti_buffers::ChannelMap;
/// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
/// use tutti_audio_queue::{QueueError, queue};
///
/// // Written at 44.1 kHz, read at 48 kHz.
/// let (_writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(64), SampleRate::HZ_44100)?;
/// let refused = end.exact().prepare(SampleRate::HZ_48000);
/// assert_eq!(
///     refused.err(),
///     Some(QueueError::RateMismatch {
///         queue: SampleRate::HZ_44100,
///         reader: SampleRate::HZ_48000,
///     })
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum QueueError {
    /// The reader runs at another sample rate than the queue is written at. A queue does not
    /// convert between rates, so convert before you write.
    #[error(
        "the queue is written at {} Hz and the reader runs at {} Hz; a queue does not convert \
         between rates", .queue.get(), .reader.get()
    )]
    RateMismatch {
        /// The rate the queue is written at.
        queue: SampleRate,
        /// The rate of the reader.
        reader: SampleRate,
    },
    /// The queue of a [`FollowReader`](crate::FollowReader) is too small for its target fill.
    #[error(
        "the queue holds {} frames and the following reader needs {} (the target fill and one \
         block's input at the fastest ratio)", .have.get(), .need.get()
    )]
    TooSmall {
        /// The smallest capacity that works: the target fill and what one block reads at the
        /// fastest ratio, with room for the resampler's window.
        need: Samples,
        /// The capacity the queue has.
        have: Samples,
    },
    /// A queue of this many frames is more bytes than memory can address.
    #[error("a queue of {} frames is more than memory can address", .capacity.get())]
    TooLarge {
        /// The capacity asked for.
        capacity: Samples,
    },
    /// The block to prepare for is longer than the queue: a read of it could never be served.
    #[error(
        "a block of {} frames is longer than the queue of {} frames", .block.get(), .have.get()
    )]
    BlockTooLong {
        /// The block asked for.
        block: Samples,
        /// The capacity the queue has.
        have: Samples,
    },
    /// A reader of this queue is alive: a queue has one at a time.
    #[error("the queue has a reader already")]
    AlreadyPrepared,
    /// The block to prepare for has no frames.
    #[error("a reader cannot be prepared for blocks of 0 frames")]
    ZeroBlock,
    /// The resampler of a following reader could not be built.
    #[error("the resampler could not be built")]
    Resampler(#[source] rubato::ResamplerConstructionError),
}

/// Why a reader gave only silence. Nothing was taken from the queue.
///
/// # Examples
///
/// ```
/// use tutti_audio_queue::tutti_buffers::{ChannelMap, PlanesBuf};
/// use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};
/// use tutti_audio_queue::{ReadError, queue};
///
/// let (_writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(64), SampleRate::HZ_48000)?;
/// let mut reader = end.exact().prepare(SampleRate::HZ_48000)?;
///
/// // Two channels asked of a mono queue.
/// let mut out = PlanesBuf::zero(ChannelMap::STEREO.channels(), Samples::new(8));
/// let refused = reader.read(Frame::new(0), &mut out.as_planes_mut());
/// assert!(matches!(refused, Err(ReadError::Width { .. })));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ReadError {
    /// The output has another number of channels than the queue.
    #[error("the queue has {} channels and the output {}", .queue.count(), .given.count())]
    Width {
        /// The channels of the queue.
        queue: ChannelCount,
        /// The channels of the output.
        given: ChannelCount,
    },
    /// A read takes more of the queue than a following reader's queue holds.
    #[error("a read this long needs a queue of {} frames and it holds {}", .need.get(), .have.get())]
    TooLong {
        /// The capacity a queue needs for this read.
        need: Samples,
        /// The capacity the queue has.
        have: Samples,
    },
}

/// A push with another number of channels than the queue's.
///
/// # Examples
///
/// See [`PushError`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WidthMismatch {
    /// The number of channels of the queue.
    pub queue: ChannelCount,
    /// The number of channels of the samples pushed.
    pub view: ChannelCount,
}

impl fmt::Display for WidthMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the queue takes frames of {} channels and the view has frames of {}",
            self.queue.count(),
            self.view.count()
        )
    }
}

impl std::error::Error for WidthMismatch {}

/// Why a push to a [`Writer`](crate::Writer) wrote nothing.
///
/// `Full` and `Disconnected` give the samples back, as [`std::sync::mpsc::TrySendError`] does.
///
/// # Examples
///
/// ```
/// use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved};
/// use tutti_audio_queue::tutti_units::{SampleRate, Samples};
/// use tutti_audio_queue::{PushError, queue};
///
/// let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(2), SampleRate::HZ_48000)?;
///
/// // Three samples do not fit a queue of two. Nothing is written.
/// let three = Interleaved::mono(&[0.1, 0.2, 0.3]);
/// let Err(PushError::Full(back)) = writer.push(three) else {
///     panic!("it did not fit");
/// };
/// assert_eq!(back.samples(), [0.1, 0.2, 0.3]);
///
/// // Stereo samples into a mono queue.
/// let stereo = Interleaved::new(&[0.0, 0.0], ChannelMap::STEREO.channels())?;
/// assert!(matches!(writer.push(stereo), Err(PushError::Width(_))));
///
/// // The reading end is gone.
/// drop(end);
/// let one = Interleaved::mono(&[0.1]);
/// assert!(matches!(writer.push(one), Err(PushError::Disconnected(_))));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PushError<T> {
    /// The queue has not room for all of it.
    Full(T),
    /// The reading end and its reader no longer exist.
    Disconnected(T),
    /// The samples have another number of channels than the queue.
    Width(WidthMismatch),
}

impl<T> fmt::Debug for PushError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full(_) => f.write_str("Full(..)"),
            Self::Disconnected(_) => f.write_str("Disconnected(..)"),
            Self::Width(width) => f.debug_tuple("Width").field(width).finish(),
        }
    }
}

impl<T> fmt::Display for PushError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full(_) => f.write_str("the queue has not room for the frames"),
            Self::Disconnected(_) => f.write_str("the reading end of the queue was dropped"),
            Self::Width(width) => width.fmt(f),
        }
    }
}

impl<T> std::error::Error for PushError<T> {}
