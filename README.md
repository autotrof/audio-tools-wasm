# wasm-audio-tool

Portable Rust/WASM audio-processing library for browser consumers. The release
build bundles the demuxers, decoders, DSP operations, and encoders into the
WASM binary; it does not invoke FFmpeg or a browser codec at runtime.

## Build

```sh
npm run build:wasm
```

This compiles `wasm32-unknown-unknown` in release mode and generates the
`pkg/` bindings used by `web/index.js`.

## Browser API

```js
import { initialize, convert, trim, setVolume } from "./web/index.js";

await initialize();
const wav = await convert(input, { format: "wav", outputType: "bytes" });
const louder = await setVolume(input, { format: "wav", gainDb: 3 });
const part = await trim(input, { format: "wav", start: 10.25, end: 20.5 });
```

`input` may be a `Uint8Array`, `ArrayBuffer`, or base64 text. Every operation
accepts `format` (`wav`, `mp3`, `ogg`, or `flac`) and `outputType` (`bytes` or
`base64`). `split` returns an array. `compress` and `setBitrate` require
`targetBitrateKbps` and only accept MP3 or OGG/Vorbis output. `merge` accepts
an array of inputs, or one input plus additional `options.inputs`.

## Processing model

The library uses two strategies:

- `Copy`: packet/container-level editing without decoding. This is fast and
  lossless, but boundaries are limited by encoded audio frames and merge
  requires compatible streams.
- `Accurate`: decode to PCM, process samples, then encode again. This is used
  for volume, fades, silence removal, compression, bitrate changes, and format
  conversion. Packet-based trim/split boundaries are intentionally rounded to
  encoded frame boundaries as specified by the API contract.

The public boundary accepts binary bytes. `base64_to_bytes` and
`bytes_to_base64` are provided for callers that receive or return base64.

Codec support is implemented with statically linked, permissively licensed
Rust crates. MP4/WebM are input-only containers for `extractAudio`.
