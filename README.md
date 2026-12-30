# tutti-stream

[![CI](https://github.com/tutti-audio/tutti-stream/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-stream/actions/workflows/ci.yml)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](Cargo.toml)

Play audio that is not all there yet, for Rust programs.

- Play recordings too long to keep in memory.
- Read WAV, AIFF, FLAC, MP3 and Ogg Vorbis files.
- Play a file made at another sample rate, or convert it once.
- Pass audio from another thread or device, even one whose clock drifts.
- The audio thread never waits for a disk.

## Example

```toml
[dependencies]
tutti-audio-paging = { git = "https://github.com/tutti-audio/tutti-stream" }
```

Ask which piece of a recording to load before it sounds:

```rust
use core::num::NonZeroUsize;
use tutti_audio_paging::tutti_buffers::ChannelCount;
use tutti_audio_paging::tutti_units::Samples;
use tutti_audio_paging::{PageShape, Step, paging};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A stereo recording of 10,000 frames, cut into pieces of 4096.
    let piece = NonZeroUsize::new(4096).ok_or("a piece has frames")?;
    let shape = PageShape::new(Samples::new(10_000), ChannelCount::STEREO, piece)?;
    let in_memory = NonZeroUsize::new(2).ok_or("two pieces")?;
    let (mut planner, _slots) = paging::<f32>(shape, in_memory, 0);

    let mut plan = planner.plan();
    plan.ahead(&[Samples::new(5000)..Samples::new(6000)])?;
    let Step::Load(loading) = plan.step() else { return Err("nothing to load".into()) };
    assert_eq!(loading.frames(), Samples::new(4096)..Samples::new(8192));
    Ok(())
}
```

## The crates

| Looking for | Use |
|---|---|
| Reading a recording a piece at a time, from a file, and converting its sample rate | [`tutti-stream`](crates/tutti-stream) |
| Passing audio from another thread or device to an audio thread | [`tutti-audio-queue`](crates/tutti-audio-queue) |
| Playing samples too large to keep in memory, loading them yourself | [`tutti-audio-paging`](crates/tutti-audio-paging) |

## More

`cargo doc --open` shows every type. The crates need Rust 1.100 or later; that minimum is raised only in a minor release.

To work on these crates, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
