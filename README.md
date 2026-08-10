# wasm-audio-tool

Library Rust/WASM untuk memproses audio di browser. Codec dan demuxer
dibundel ke dalam binary WASM, sehingga runtime tidak membutuhkan FFmpeg atau
codec browser.

## Build

```sh
npm run build:wasm
```

Perintah tersebut membangun target `wasm32-unknown-unknown` dan menghasilkan
binding browser di `pkg/`.

## Inisialisasi

```js
import {
  initialize, split, merge, trim, compress, setVolume, fadeIn, fadeOut,
  setBitrate, removeSilence, extractAudio, convert,
  splitStream, mergeStream, trimStream, compressStream, setVolumeStream,
  fadeInStream, fadeOutStream, setBitrateStream, removeSilenceStream,
  extractAudioStream, convertStream,
} from "./web/index.js";

await initialize();
```

Panggil `initialize()` satu kali sebelum menggunakan operasi apa pun.

## Dua mode API

Setiap operasi tersedia dalam dua mode:

| Mode | Input | Output | Kegunaan |
| --- | --- | --- | --- |
| Paket | `Uint8Array`, `ArrayBuffer`, atau base64 | bytes atau base64 | API sederhana dan hasil langsung |
| Stream | `ReadableStream<Uint8Array>` | `ReadableStream<Uint8Array>` | Menghindari buffer gabungan penuh di JavaScript |

API paket menggunakan nama biasa, misalnya `convert()` dan `setVolume()`.
API stream menggunakan akhiran `Stream`, misalnya `convertStream()` dan
`setVolumeStream()`.

Mode stream saat ini membaca seluruh stream ke heap WASM sebelum codec
memprosesnya. Hasil file baru dikembalikan setelah proses selesai agar header
WAV/format output tetap valid. Jadi mode ini mengurangi salinan buffer di
JavaScript, tetapi belum melakukan decode, DSP, dan encode per segmen.

Mode stream hanya menggunakan bytes. `outputType: "base64"` hanya tersedia
untuk mode paket.

## Daftar operasi

| Operasi paket | Operasi stream | Opsi penting |
| --- | --- | --- |
| `split()` | `splitStream()` | `points: number[]` |
| `merge()` | `mergeStream()` | array input atau `options.inputs` |
| `trim()` | `trimStream()` | `start`, `end` dalam detik |
| `compress()` | `compressStream()` | `targetBitrateKbps` |
| `setVolume()` | `setVolumeStream()` | `gainDb`, positif atau negatif |
| `fadeIn()` | `fadeInStream()` | `duration` dalam detik |
| `fadeOut()` | `fadeOutStream()` | `duration` dalam detik |
| `setBitrate()` | `setBitrateStream()` | `bitrateKbps` atau `targetBitrateKbps` |
| `removeSilence()` | `removeSilenceStream()` | `preset`: `conservative`, `normal`, `aggressive` |
| `extractAudio()` | `extractAudioStream()` | `format` output |
| `convert()` | `convertStream()` | `format` output |

Semua operasi paket mengembalikan Promise. `split()` mengembalikan array
hasil, sedangkan operasi paket lainnya mengembalikan satu hasil.

Pada mode stream, `splitStream()` mengembalikan array `ReadableStream`; mode
stream lainnya mengembalikan satu `ReadableStream`.

## Format

Format output audio yang tersedia:

- `wav`
- `mp3`
- `ogg` atau `vorbis`
- `flac`

MP4 dan WebM digunakan sebagai container input untuk mengambil audio. Keduanya
bukan format output.

Operasi `compress()` dan `setBitrate()` membutuhkan `targetBitrateKbps` atau
`bitrateKbps`, dan hanya berlaku untuk output MP3 atau OGG/Vorbis.

## Contoh mode paket

### Mengubah format WAV

```js
const input = await fetch("./input.mp3").then((response) => response.arrayBuffer());

const wavBytes = await convert(input, {
  format: "wav",
  outputType: "bytes",
});
```

### Mengubah hasil menjadi base64

```js
const wavBase64 = await convert(input, {
  format: "wav",
  outputType: "base64",
});
```

### Memotong audio

```js
const part = await trim(input, {
  format: "wav",
  start: 10.25,
  end: 20.5,
  outputType: "bytes",
});
```

`trim()` dan `split()` dapat menggunakan packet-copy tanpa decode jika format
input dan output kompatibel. Karena itu batas waktunya dapat dibulatkan ke
batas frame audio.

### Volume dan fade

```js
const louder = await setVolume(input, {
  format: "wav",
  gainDb: 3,
});

const faded = await fadeIn(input, {
  format: "wav",
  duration: 2,
});

const ended = await fadeOut(input, {
  format: "wav",
  duration: 3,
});
```

Nilai `gainDb` positif memperbesar volume, sedangkan nilai negatif
mengecilkannya.

### Kompresi dan bitrate

```js
const compressed = await compress(input, {
  format: "mp3",
  targetBitrateKbps: 96,
});

const encoded = await setBitrate(input, {
  format: "ogg",
  bitrateKbps: 128,
});
```

### Menghapus keheningan

```js
const withoutSilence = await removeSilence(input, {
  format: "wav",
  preset: "normal",
});
```

### Split dan merge

```js
const parts = await split(input, {
  format: "wav",
  points: [30, 60, 90],
});

const merged = await merge([firstInput, secondInput], {
  format: "wav",
});
```

Input untuk `merge()` harus memiliki parameter stream yang kompatibel, seperti
sample rate, jumlah channel, codec, dan parameter container.

### Mengambil audio dari MP4 atau WebM

```js
const video = await fetch("./video.mp4").then((response) => response.arrayBuffer());

const audio = await extractAudio(video, {
  format: "wav",
  outputType: "bytes",
});
```

## Contoh mode stream

Mode stream cocok digunakan dengan `File.stream()` atau response body dari
`fetch()`.

```js
const file = document.querySelector("input[type=file]").files[0];

const outputStream = await setVolumeStream(file.stream(), {
  format: "wav",
  gainDb: 3,
});

const outputBlob = await new Response(outputStream).blob();
```

Contoh konversi video stream:

```js
const response = await fetch("./video.mp4");

const audioStream = await extractAudioStream(response.body, {
  format: "wav",
});

const audioBlob = await new Response(audioStream).blob();
```

Contoh `splitStream()`:

```js
const streams = await splitStream(file.stream(), {
  format: "wav",
  points: [30, 60],
});

const blobs = await Promise.all(
  streams.map((stream) => new Response(stream).blob()),
);
```

## Model pemrosesan

Ada dua model internal:

- Packet-copy: cepat dan lossless, tetapi hanya dapat digunakan jika batas
  frame serta kompatibilitas stream memungkinkan.
- Accurate: decode ke PCM, menjalankan operasi sample/DSP, lalu encode kembali.

Volume, fade, penghapusan silence, kompresi, perubahan bitrate, konversi
format, dan ekstraksi audio menggunakan model accurate.

## Validasi file contoh

Pengujian langsung pada file proyek berhasil untuk:

- WAV 66 MB: `trim`, `setVolume`, dan `trimStream`.
- MP4 21 MB: konversi/ekstraksi ke WAV melalui mode paket dan stream.

Pada pengujian tersebut, ekstraksi MP4 menghasilkan WAV sekitar 1,8 MB.
