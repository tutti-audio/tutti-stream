# Contributing to tutti-stream

## What belongs here

This repository holds audio that is not all at hand when it is read: a recording that stays on
disk, or that another thread is still producing. It has the buffers between the two sides, what
decides which frames to load next, and the readers over the decoders.

It holds no node of a graph and no work that a graph runs: that is
[tutti-nodes](https://github.com/tutti-audio/tutti-nodes)', which builds on these crates. Decoding a
file format is [tutti-audio-formats](https://github.com/tutti-audio/tutti-audio-formats)', reading
the frames of a sample is [tutti-dsp](https://github.com/tutti-audio/tutti-dsp)'s, and the
real-time primitives are [tutti-rt](https://github.com/tutti-audio/tutti-rt)'s.

## The crates

| Level | Crate | Holds |
|---|---|---|
| 0 | [`tutti-audio-queue`](crates/tutti-audio-queue) | A queue of frames between two threads: `queue` gives a `Writer` and a `ReadEnd`, which makes an `ExactReader` or a `FollowReader` that resamples to follow the writer's clock, steered by `FillController`. `std`. |
| 0 | [`tutti-audio-paging`](crates/tutti-audio-paging) | Playing samples too long to keep in memory: pages of their frames in a fixed number of slots, the swap messages that fill and empty them, and the plan of what to load next. No file I/O and no thread. `no_std` (with `alloc`). |
| 1 | [`tutti-stream`](crates/tutti-stream) | Recorded audio read by position: `AudioSource`, `MemorySource` and the decoders' sources, `ResampledSource` and `Conversion` to another sample rate, and `Feeder` and `VoiceFeeder`, which load pages on one thread for an audio thread to read. It starts no thread. `std`. |

A crate depends only on crates of a lower level. `ci/check-layers.sh` checks that, and that the
table says so.

The adapters of `tutti-stream` over WAV, AIFF, FLAC, MP3 and Ogg Vorbis files are each behind the
feature of its format, and CI builds each alone.

## Decisions

Why things are as they are. The behaviour itself is in the documentation of each type.

### Paging

- The audio side and the loading side share nothing. A page goes to the audio side in a swap and the page it
  replaced comes back in the answer, so the audio thread never allocates, frees, locks or waits, and the crate
  needs no thread, file or lock of its own. It builds without `std`.
- A page that is late is not waited for: what a voice plays then is a slide to silence and back (`LateFade`),
  stepped frame by frame so that it does not depend on the block.
- The feeder knows no transport: `Feeder::fill` is given spans of stored frames in order of need. Two `rtrb` rings
  of one place a slot carry the slots, and a slot has one swap unanswered, so neither ring is full and no buffer
  is freed on the audio side. There is no loom model of them: the only shared state is the rings, and `rtrb` is not
  built on loom's atomics.

### The queue's following reader

What a caller is promised:

1. For reads of the length prepared for, a target that covers the read's input, the largest burst
   between two reads and a second of drift, in a queue with room for one burst above it, gives no
   gap and refuses no push.
2. A longer read raises the target and silences nothing, unless the queue has less than that read
   takes.
3. `TooLong` means the queue cannot hold what the read takes.

- **The caller states the burst**, and the reader does not learn it. What counts is all that
  arrives between two reads, in however many pushes, and whoever drives the writer knows that
  before the first one.
- **The target only rises** because a read of a length that came once comes again. The price is
  delay, which the lead readings state.
- **A rise moves the drift loop's set point with it.** Left where it was, the loop would drain the
  queue back to the old depth.
- **A refused push lowers what the reader is after**, since a queue with too little room never
  gets there. Before there is a set point, the next start waits for less. After, only a reader that
  reads as slowly as it can lowers it: a reader that stalls also fills its queue, and would
  otherwise lose depth at each stall with nothing to give it back.

### Sources and conversion

- A source at another rate is converted before it plays, as a value the app runs, or read at the other rate as it
  plays (`ResampledSource`), which gives the same audio. Where the source fails, `ResampledSource` gives none of
  the block that reaches the failure, so it stops short of where a conversion does.
- The sink of a conversion states the rate (an `AudioSink` has a `SignalSpec`; an `AudioBuf` is the sink in
  memory), and its channels are the source's or the conversion is refused.
- A `step` reads at most a chunk. The app reads progress between steps and drops the conversion to stop: there is
  no callback and no flag.
- A source that fails is converted up to the failure, so what the sink has does not depend on the chunk.
- The FFT block is at least 4096 frames at the lower rate: the conversion is offline, so the delay costs nothing.
  Between two rates, a ratio needing blocks of more than 2^22 frames, or a rate with a part of a hertz, is refused.
- A WAV or AIFF source takes its float as a type parameter, so that a 64-bit float file is refused at open by an
  `f32` source rather than narrowed. A 32-bit one is read as either float. FLAC reads as either float; MP3 and
  Vorbis are decoded in `f32`, and an `f64` source gives the same values.
- The converted copy on disk is a float WAV (`WavSink`), which may grow past 4 GiB (RF64).
- Opening has one refusal type, `OpenError<E>`: the decoder's error, no stated length, samples the source does not
  read, or another part after the first. A read gives the decoder's own error.

## Open points

- **A chain is not read.** A file appended to another, or an Ogg file with several streams, is refused at open
  (`OpenError::LaterParts`): a source states one length and reads any place of it. Reading a chain whole needs the
  length of all its parts and a seek back into an earlier one, which the decoders do not have.
- **A second native FLAC file appended to the first is not refused at open.** It breaks RFC 9639, and `tutti-flac`
  looks at what follows the last frame only when it decodes that frame in order, so finding it would take reading
  the file at each open. A conversion, a `ResampledSource` and a feeder read the first and leave it out without an
  error; a read of the source that asks for more than is left fails with `DecodeError::InvalidData`.
- **A FLAC file whose format changes opens and fails at the change.** Its length counts every part, and a read that
  reaches the next one fails with `DecodeError::PartEnd`.

## Checks

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked
cargo deny check
ci/check-revisions.sh Cargo.lock
ci/check-layers.sh
```

`.github/workflows/ci.yml` also lints and tests with no features, builds the crates that are not
`std` only for targets with no `std`, checks the minimal dependency versions and the oldest
toolchain, and checks what each package holds.

Each README's Rust examples are compiled as tests through a `ReadmeDoctests` item in the crate's
`lib.rs`. The repository README and the `[dependencies]` blocks are not checked.

## Unsafe code

The crates have no `unsafe`.

## Benchmarks

`cargo bench -p tutti-audio-paging --bench window` measures a voice's read through a window.

## Minimum Rust version

Rust 1.100, the toolchain `rust-toolchain.toml` pins. Raising it is a minor release.

## Releasing

See [RELEASING.md](RELEASING.md).
