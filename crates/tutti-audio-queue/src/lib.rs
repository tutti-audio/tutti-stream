//! Pass audio from one thread to another, across two clocks if need be.
//!
//! One side of a queue writes audio as it has it: a decoder thread, a microphone, a network
//! stream. The other side, usually an audio thread, reads it in the pieces its sound card asks
//! for. Neither side waits for the other.
//!
//! # Quick start
//!
//! ```
//! use tutti_audio_queue::queue;
//! use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved, PlanesBuf};
//! use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};
//!
//! // A queue of 4096 mono frames at 48 kHz: the writer, and the end it is read from.
//! let rate = SampleRate::HZ_48000;
//! let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(4096), rate)?;
//! let mut reader = end.exact().prepare(rate)?;
//!
//! // The writing side. This never waits.
//! writer.push(Interleaved::mono(&[0.25, 0.5, -0.5]))?;
//!
//! // The audio thread: read four frames. The queue has three, so the last one is silence.
//! let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(4));
//! reader.read(Frame::new(0), &mut out.as_planes_mut())?;
//! assert_eq!(out.as_planes().plane(0), [0.25, 0.5, -0.5, 0.0]);
//! assert_eq!(writer.losses(), Samples::new(1));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Which reader?
//!
//! The question is whose *clock* sets the pace of the writer. A clock is what decides how long one
//! sample lasts, and two devices never agree exactly.
//!
//! - [`ReadEnd::exact`] gives an [`ExactReader`], which reads samples exactly as written. Take it
//!   when the writer keeps pace with the reader: it reads a file and waits when the queue is full,
//!   or it is timed by the same sound card.
//! - [`ReadEnd::follow`] gives a [`FollowReader`], for a writer that runs on its own clock, which
//!   *drifts* against the reader's: a second sound card, a microphone on another device, a stream
//!   from a network. It reads very slightly faster or slower to keep up, so the queue neither
//!   fills nor runs dry.
//!
//! Each `prepare` makes a reader on the thread that sets things up, and the reader goes to the
//! thread that reads. Set it up again after the reader is dropped, for another block size.
//!
//! # Writing
//!
//! [`Writer::push`] writes everything or nothing and returns at once. When the queue is full it
//! hands the samples back, so you can try again later. When a queue runs out, the reader gives
//! silence and counts the missing frames, which [`Writer::losses`] returns.
//!
//! Both readers run at the rate the queue is written at. They do not convert between rates, such
//! as 44 100 Hz to 48 000 Hz.
//!
//! # Which frame was heard when
//!
//! [`Positions`] says which written frame the reader gave at which of its own frames, to line up
//! a recording with what was played.
//!
//! # A control loop of your own
//!
//! [`FillController`] is the loop a [`FollowReader`] steers with: from how full a queue is, how
//! fast to read it.
//!
//! # Types from other crates
//!
//! The crates whose types this one takes and gives are re-exported at its root, such as
//! [`tutti_units`]. Use them from there, and you need not add them to your `Cargo.toml` at a
//! matching version.
//!
//! # Crate features
//!
//! - `serde` (off by default): `Serialize` and `Deserialize` for [`ClockRatio`] and
//!   [`LoopBandwidth`].
//!
//! The crate needs the standard library and 64-bit atomics.
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(not(target_has_atomic = "64"))]
compile_error!(
    "tutti-audio-queue needs native 64-bit atomics: it passes audio and its counts from one thread \
     to another. There is no pure form of it: code on one thread passes its tutti-buffers views \
     straight on."
);

mod controller;
mod end;
mod error;
mod exact;
mod follow;
mod lend;
mod position;
mod writer;

pub use controller::{ClockRatio, FillController, LoopBandwidth};
pub use end::{ReadEnd, queue};
pub use error::{PushError, QueueError, ReadError, WidthMismatch};
pub use exact::{ExactEnd, ExactReader};
pub use follow::{FollowReader, FollowReadings, FollowingEnd, OUTPUT_DELAY, following_capacity};
pub use position::{Position, Positions};
pub use writer::Writer;

/// The resampling crate: a [`FollowReader`]'s sample type also implements its
/// [`Sample`](rubato::Sample).
pub use rubato;
/// The channel layouts, sample types and blocks of audio this crate's API names, re-exported.
pub use tutti_buffers;
/// The units, such as hertz or samples, of the values this crate takes and gives, re-exported.
pub use tutti_units;

// An app moves a writer to one thread and a reader to another, and reads the counts from any.
const _: () = {
    const fn crosses_threads<T: Send>() {}
    const fn shared_between_threads<T: Send + Sync>() {}
    crosses_threads::<Writer<f32>>();
    crosses_threads::<Writer<f64>>();
    crosses_threads::<ExactReader<f32>>();
    crosses_threads::<FollowReader<f32>>();
    crosses_threads::<ExactEnd<f64>>();
    crosses_threads::<FollowingEnd<f64>>();
    shared_between_threads::<FollowReadings>();
    shared_between_threads::<Positions>();
};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
