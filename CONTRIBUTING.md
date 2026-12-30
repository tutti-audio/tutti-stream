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

A crate depends only on crates of a lower level.

The adapters of `tutti-stream` over WAV, AIFF, FLAC, MP3 and Ogg Vorbis files are each behind the
feature of its format, and CI builds each alone.

## Checks

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked
cargo deny check
ci/check-revisions.sh Cargo.lock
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
