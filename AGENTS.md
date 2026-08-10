# AGENTS.md

- Jangan berasumsi. Jika ada ambiguitas atau informasi yang kurang, tanyakan terlebih dahulu.
- Investigasi repository dan konteks yang relevan sebelum memberikan jawaban atau melakukan perubahan.
- Gunakan cara implementasi yang sederhana jika sudah cukup dan sesuai best practice.
- Hindari over-engineering yang tidak diperlukan.
- Jika implementasi tidak memungkinkan, jelaskan bahwa implementasi tersebut tidak memungkinkan; jangan memaksakan solusi pengganti tanpa persetujuan.
- Jika implementasi terlalu kompleks, minta konfirmasi sebelum mengerjakannya.

## Ketentuan fitur audio

- `compress`: pengguna harus dapat mengatur tingkat atau target kompresi.
- `set volume`: pengguna harus dapat mengatur volume lebih tinggi atau lebih rendah.
- `fade in` dan `fade out`: pengguna harus dapat mengatur durasinya.
- `set bitrate`: pengguna harus dapat menentukan bitrate output.
- `convert`: pengguna harus dapat menentukan format output, termasuk output sebagai base64.
- Input audio dapat berupa bytes maupun base64.
- Output operasi dapat berupa audio bytes maupun base64.
- Operasi packet-level seperti merge, split, dan trim boleh memakai mode tanpa decode jika batas frame dan kompatibilitas stream memungkinkan.
- Operasi yang membutuhkan presisi sample atau DSP harus memakai decode ke PCM lalu encode kembali.
