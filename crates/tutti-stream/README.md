# tutti-stream

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/tutti-audio/tutti-stream/blob/main/Cargo.toml)

Read recorded audio that is too long to keep in memory, or has another sample rate.

- Play a long recording, keeping only the part about to be heard.
- Read WAV, AIFF, FLAC, MP3 and Ogg Vorbis files.
- Play a file made at another sample rate, or convert it once, with a progress bar if you like.

## Example

```toml
[dependencies]
tutti-stream = { git = "https://github.com/tutti-audio/tutti-stream" }
```

Ten seconds of audio are read a page at a time, only where they are needed:

```rust
use std::num::NonZeroUsize;
use tutti_stream::tutti_buffers::AudioBuf;
use tutti_stream::tutti_dsp_sample::FrameAccess;
use tutti_stream::tutti_units::{SampleRate, Samples};
use tutti_stream::{Feeder, FillProgress, MemorySource, LoadRequest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Frame `n` of this recording has the value `n`. In a program it is a file.
    let audio: Vec<f32> = (0..480_000).map(|n| n as f32).collect();
    let source = MemorySource::new(AudioBuf::from_mono(SampleRate::HZ_48000, &audio));

    // Pages of 4096 frames, and four slots to keep them in.
    let page = NonZeroUsize::new(4096).unwrap();
    let slots = NonZeroUsize::new(4).unwrap();
    let (mut feeder, mut pages) = Feeder::<f32, _>::new(source, page, slots, 0)?;

    // Loading side: ask for the frames about to be played. Each call reads one page at most.
    let soon = [Samples::new(0)..Samples::new(8192)];
    while feeder.fill(&mut LoadRequest::new(&soon), &mut [])? == FillProgress::PageSent {}

    // Audio side: take in what has arrived, then read channel 0.
    pages.drain();
    assert_eq!(pages.slots().get(0, 5000), Some(5000.0));
    assert_eq!(pages.slots().get(0, 100_000), None); // never asked for, so not loaded
    Ok(())
}
```

The [documentation of the crate](https://github.com/tutti-audio/tutti-stream/blob/main/crates/tutti-stream/src/lib.rs) converts a file to another sample rate, and says which type to use for what. Build it with `cargo doc --open -p tutti-stream --all-features`.

The features `wav`, `aiff`, `flac`, `mp3` and `vorbis` add the reader for that format, and `serde` saves and loads settings. All are off by default. The crate needs the standard library and Rust 1.100 or later; that minimum is raised only in a minor release.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/tutti-audio/tutti-stream/blob/main/LICENSE-APACHE) or [MIT license](https://github.com/tutti-audio/tutti-stream/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
