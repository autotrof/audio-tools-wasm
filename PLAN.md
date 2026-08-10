# WASM Audio Tool untuk Browser

## Ringkasan

Bangun library Rust yang menghasilkan binary WASM mandiri beserta loader JavaScript proyek sendiri. Tidak ada FFmpeg, plugin browser, atau library sistem yang dibutuhkan saat runtime. Dukungan input: WAV, MP3, OGG/Vorbis, FLAC, M4A/AAC, serta MP4/WebM untuk ekstraksi audio. Dukungan output: WAV, MP3, OGG/Vorbis, FLAC; setiap hasil dapat dikembalikan sebagai `Uint8Array` atau teks base64.

## Perubahan implementasi

- Ganti placeholder `process_audio` dengan fungsi JavaScript per fitur:
  `split`, `merge`, `trim`, `compress`, `setVolume`, `fadeIn`, `fadeOut`, `setBitrate`, `removeSilence`, `extractAudio`, dan `convert`.
- Semua fungsi menerima input `Uint8Array` atau base64, serta opsi output `{ format, outputType }`; `outputType` bernilai `bytes` atau `base64`. `split` mengembalikan array hasil.
- Gunakan satu representasi PCM internal untuk operasi DSP dan transcoding. Input diproses melalui parser/decoder yang dibundel statis ke WASM; encoder dipilih berdasarkan format output.
- `compress` berarti mengecilkan ukuran file dengan `targetBitrateKbps`; hanya valid untuk output MP3 dan OGG/Vorbis. `setBitrate` memiliki batas yang sama. WAV dan FLAC akan mengembalikan error jelas jika diberi target bitrate.
- Volume memakai `gainDb`; fade dan trim memakai detik desimal. Sample rate dan jumlah channel dipertahankan bila didukung encoder; jika tidak dapat diwakili, kembalikan error—tanpa perubahan diam-diam.
- `removeSilence` menerima preset `conservative`, `normal`, atau `aggressive`, dengan durasi hening minimum 0,5 detik dan ambang berturut-turut -45, -35, dan -25 dBFS.
- `split` menerima daftar titik potong detik. `split`, `trim`, dan `merge` memakai packet/frame copy lossless tanpa encode ulang; titik waktu dibulatkan ke batas frame. Merge hanya menerima stream yang kompatibel (container, codec, sample rate, channel, dan parameter stream sama); selain itu mengembalikan error.
- `extractAudio` menerima MP4 atau WebM, memilih stream audio utama, lalu decode dan encode ke salah satu format output yang didukung.
- Tambahkan build release target `wasm32-unknown-unknown` dan loader web dari `wasm-bindgen`; codec/container dikompilasi ke binary WASM. Hanya gunakan dependency berlisensi Apache/MIT/BSD/MPL atau setara yang tidak mewajibkan aplikasi pemakai membuka source code.

## Pengujian

- Uji bytes dan base64 untuk seluruh operasi dan setiap format output.
- Uji DSP: gain dB, durasi fade, trim, penghapusan hening untuk tiga preset, dan target bitrate.
- Uji packet-copy: hasil split/trim dibulatkan ke frame, merge stream kompatibel berhasil, stream tidak kompatibel gagal dengan pesan yang jelas.
- Uji transcode dari WAV/MP3/OGG/FLAC/M4A-AAC dan ekstraksi audio dari MP4/WebM.
- Bangun binary release WASM dan jalankan smoke test melalui loader pada browser headless untuk memastikan tidak ada dependency runtime eksternal.

## Asumsi

- OGG output berarti Ogg Vorbis, bukan Ogg Opus.
- MP4/WebM hanya format input untuk ekstraksi audio; tidak menjadi format output.
- Operasi DSP dan perubahan codec/bitrate selalu decode ke PCM lalu encode kembali.
