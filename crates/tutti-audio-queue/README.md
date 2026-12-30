# tutti-audio-queue

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/tutti-audio/tutti-stream/blob/main/Cargo.toml)

Pass audio from one thread to another, across two clocks if need be.

- The audio thread never waits, locks or allocates.
- Keeps up with a second sound card or a microphone whose clock drifts, with no clicks.
- Says which written sample was heard when.

## Example

```toml
[dependencies]
tutti-audio-queue = { git = "https://github.com/tutti-audio/tutti-stream" }
```

Write on one side, read on the other (in one thread here):

```rust
use tutti_audio_queue::queue;
use tutti_audio_queue::tutti_buffers::{ChannelMap, Interleaved, PlanesBuf};
use tutti_audio_queue::tutti_units::{Frame, SampleRate, Samples};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rate = SampleRate::HZ_48000;
    let (mut writer, end) = queue::<f32>(ChannelMap::MONO, Samples::new(4096), rate)?;
    let mut reader = end.exact().prepare(rate)?;

    writer.push(Interleaved::mono(&[0.25, 0.5, -0.5]))?;

    let mut out = PlanesBuf::zero(ChannelMap::MONO.channels(), Samples::new(4));
    reader.read(Frame::new(0), &mut out.as_planes_mut())?;
    assert_eq!(out.as_planes().plane(0), [0.25, 0.5, -0.5, 0.0]);
    Ok(())
}
```

The [documentation of the crate](https://github.com/tutti-audio/tutti-stream/blob/main/crates/tutti-audio-queue/src/lib.rs) says which reader to take. Build it with `cargo doc --open -p tutti-audio-queue`.

The optional `serde` feature saves and loads the loop's settings. The crate needs the standard library, 64-bit atomics and Rust 1.100 or later; that minimum is raised only in a minor release.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/tutti-audio/tutti-stream/blob/main/LICENSE-APACHE) or [MIT license](https://github.com/tutti-audio/tutti-stream/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
