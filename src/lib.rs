use base64::{Engine as _, engine::general_purpose::STANDARD};
use flacenc::error::Verify;
use flacenc::{bitsink::ByteSink, component::BitRepr};
use js_sys::{Array, Uint8Array};
use serde::Deserialize;
use std::io::Cursor;
use symphonia::core::{
    codecs::audio::AudioDecoderOptions, codecs::registry::CodecRegistry,
    errors::Error as SymphoniaError, formats::FormatOptions, formats::TrackType,
    formats::probe::Hint, io::MediaSourceStream, meta::MetadataOptions,
};
use symphonia_adapter_opus_rs::OpusAdapter;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessingMode {
    Copy,
    Accurate,
}

#[derive(Clone, Debug)]
struct Pcm {
    samples: Vec<f32>,
    sample_rate: u32,
    channels: u16,
}

#[derive(Clone, Copy, Debug)]
struct WavInfo {
    data_offset: usize,
    data_len: usize,
    channels: u16,
    sample_rate: u32,
    block_align: usize,
    bits_per_sample: u16,
    audio_format: u16,
}

#[derive(Clone, Copy, Debug)]
struct Mp3Frame {
    start: usize,
    end: usize,
    samples: usize,
    sample_rate: u32,
    channels: u16,
    version: u8,
    layer: u8,
    channel_mode: u8,
}

#[derive(Clone, Debug)]
struct OggAudioPacket {
    data: Vec<u8>,
    duration: u64,
}

#[derive(Clone, Debug)]
struct FlacPacket {
    data: Vec<u8>,
    duration: u64,
}

struct BitCursor<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl<'a> BitCursor<'a> {
    fn new(bytes: &'a [u8], bit: usize) -> Self {
        Self { bytes, bit }
    }
    fn read(&mut self, count: usize) -> Result<u64, String> {
        if count > 64 {
            return Err("invalid FLAC bit width".into());
        }
        let mut value = 0u64;
        for _ in 0..count {
            let byte = self.bit / 8;
            let offset = 7 - (self.bit % 8);
            let bit = (*self.bytes.get(byte).ok_or("truncated FLAC frame")? >> offset) & 1;
            value = (value << 1) | bit as u64;
            self.bit += 1;
        }
        Ok(value)
    }
    fn skip(&mut self, mut count: usize) -> Result<(), String> {
        while count > 0 {
            let step = count.min(64);
            self.read(step)?;
            count -= step;
        }
        Ok(())
    }
    fn unary(&mut self) -> Result<usize, String> {
        let mut count = 0;
        loop {
            if self.read(1)? == 1 {
                return Ok(count);
            }
            count += 1;
            if count > self.bytes.len() * 8 {
                return Err("invalid FLAC Rice code".into());
            }
        }
    }
    fn align(&mut self) {
        self.bit = (self.bit + 7) & !7;
    }
    fn position(&self) -> usize {
        self.bit
    }
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(default)]
struct Options {
    format: Option<String>,
    output_type: Option<String>,
    start: Option<f64>,
    end: Option<f64>,
    points: Option<Vec<f64>>,
    gain_db: Option<f64>,
    duration: Option<f64>,
    target_bitrate_kbps: Option<u32>,
    bitrate_kbps: Option<u32>,
    preset: Option<String>,
    inputs: Option<Vec<String>>,
}

#[wasm_bindgen]
pub fn base64_to_bytes(value: &str) -> Result<Vec<u8>, JsValue> {
    STANDARD
        .decode(value)
        .map_err(|e| JsValue::from_str(&format!("invalid base64 input: {e}")))
}

#[wasm_bindgen]
pub fn bytes_to_base64(value: &[u8]) -> String {
    STANDARD.encode(value)
}

#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

fn error(message: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&message.to_string())
}

fn read_u16_le(bytes: &[u8], at: usize) -> Result<u16, String> {
    let end = at.checked_add(2).ok_or("invalid audio offset")?;
    bytes
        .get(at..end)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .ok_or("truncated audio header".into())
}

fn read_u32_le(bytes: &[u8], at: usize) -> Result<u32, String> {
    let end = at.checked_add(4).ok_or("invalid audio offset")?;
    bytes
        .get(at..end)
        .map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
        .ok_or("truncated audio header".into())
}

fn parse_wav(input: &[u8]) -> Result<WavInfo, String> {
    if input.len() < 12 || &input[0..4] != b"RIFF" || &input[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE stream".into());
    }
    let mut pos = 12usize;
    let mut fmt = None;
    let mut data = None;
    while pos.checked_add(8).ok_or("invalid WAV chunk offset")? <= input.len() {
        let size = read_u32_le(input, pos + 4)? as usize;
        let body = pos + 8;
        let end = body.checked_add(size).ok_or("WAV chunk is too large")?;
        if end > input.len() {
            return Err("truncated WAV chunk".into());
        }
        match &input[pos..pos + 4] {
            b"fmt " if size >= 16 => {
                fmt = Some((
                    read_u16_le(input, body)?,
                    read_u16_le(input, body + 2)?,
                    read_u32_le(input, body + 4)?,
                    read_u16_le(input, body + 12)?,
                    read_u16_le(input, body + 14)?,
                ))
            }
            b"data" => {
                data = Some((body, size));
                break;
            }
            _ => {}
        }
        pos = end + (size & 1);
    }
    let (audio_format, channels, sample_rate, block_align, bits_per_sample) =
        fmt.ok_or("WAV fmt chunk not found")?;
    let (data_offset, data_len) = data.ok_or("WAV data chunk not found")?;
    if audio_format != 1 || bits_per_sample != 16 {
        return Err("lossless WAV packet-copy requires 16-bit PCM".into());
    }
    if channels == 0 || block_align == 0 || sample_rate == 0 || data_len % block_align as usize != 0
    {
        return Err("WAV stream has invalid PCM frame parameters".into());
    }
    Ok(WavInfo {
        data_offset,
        data_len,
        channels,
        sample_rate,
        block_align: block_align as usize,
        bits_per_sample,
        audio_format,
    })
}

fn patch_wav(
    input: &[u8],
    info: WavInfo,
    start_frame: usize,
    end_frame: usize,
) -> Result<Vec<u8>, String> {
    let start = info
        .data_offset
        .checked_add(start_frame * info.block_align)
        .ok_or("WAV frame range is too large")?;
    let end = info
        .data_offset
        .checked_add(end_frame * info.block_align)
        .ok_or("WAV frame range is too large")?;
    if start > end || end > info.data_offset + info.data_len {
        return Err("WAV frame range is outside the data chunk".into());
    }
    let mut output = input[..info.data_offset].to_vec();
    output.extend_from_slice(&input[start..end]);
    output.extend_from_slice(&input[info.data_offset + info.data_len..]);
    let data_size = end - start;
    if output.len() > u32::MAX as usize || data_size > u32::MAX as usize {
        return Err("WAV output is too large".into());
    }
    let output_size = output.len() as u32;
    output[4..8].copy_from_slice(&output_size.saturating_sub(8).to_le_bytes());
    output[info.data_offset - 4..info.data_offset]
        .copy_from_slice(&(data_size as u32).to_le_bytes());
    Ok(output)
}

fn parse_mp3_header(bytes: &[u8], at: usize) -> Option<Mp3Frame> {
    let h = bytes.get(at..at + 4)?;
    if h[0] != 0xff || h[1] & 0xe0 != 0xe0 {
        return None;
    }
    let version = (h[1] >> 3) & 3;
    if version == 1 {
        return None;
    }
    let layer = (h[1] >> 1) & 3;
    if layer != 1 {
        return None;
    }
    let bitrate_index = h[2] >> 4;
    let rate_index = (h[2] >> 2) & 3;
    if bitrate_index == 0 || bitrate_index == 15 || rate_index == 3 {
        return None;
    }
    let bitrates = if version == 3 {
        [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
        ]
    } else {
        [
            0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
        ]
    };
    let base_rates = [44100, 48000, 32000];
    let mut sample_rate = base_rates[rate_index as usize];
    if version == 2 {
        sample_rate /= 2;
    } else if version == 0 {
        sample_rate /= 4;
    }
    let padding = ((h[2] >> 1) & 1) as usize;
    let frame_len = if version == 3 {
        144000usize * bitrates[bitrate_index as usize] as usize / sample_rate as usize + padding
    } else {
        72000usize * bitrates[bitrate_index as usize] as usize / sample_rate as usize + padding
    };
    if frame_len < 4 || at + frame_len > bytes.len() {
        return None;
    }
    Some(Mp3Frame {
        start: at,
        end: at + frame_len,
        samples: if version == 3 { 1152 } else { 576 },
        sample_rate,
        channels: if h[3] >> 6 == 3 { 1 } else { 2 },
        version,
        layer,
        channel_mode: h[3] >> 6,
    })
}

fn parse_mp3(input: &[u8]) -> Result<(usize, usize, Vec<Mp3Frame>), String> {
    let mut start = 0usize;
    if input.starts_with(b"ID3") && input.len() >= 10 {
        let size = ((input[6] as usize & 0x7f) << 21)
            | ((input[7] as usize & 0x7f) << 14)
            | ((input[8] as usize & 0x7f) << 7)
            | (input[9] as usize & 0x7f);
        start = 10usize
            .checked_add(size)
            .ok_or("MP3 ID3 header is too large")?;
    }
    let mut frames = Vec::new();
    let mut pos = start;
    while pos + 4 <= input.len() {
        if let Some(frame) = parse_mp3_header(input, pos) {
            pos = frame.end;
            frames.push(frame);
        } else {
            pos += 1;
        }
    }
    if frames.is_empty() {
        return Err("MP3 frames not found".into());
    }
    Ok((start, pos, frames))
}

fn packet_copy_wav(
    input: &[u8],
    operation: &str,
    options: &Options,
) -> Result<Vec<Vec<u8>>, String> {
    let info = parse_wav(input)?;
    let total = info.data_len / info.block_align;
    let frame_at =
        |seconds: f64| -> usize { (seconds.max(0.0) * info.sample_rate as f64).floor() as usize };
    match operation {
        "trim" => {
            let start = frame_at(options.start.ok_or("trim requires start")?);
            let end = frame_at(options.end.ok_or("trim requires end")?).min(total);
            if end <= start {
                return Err("trim end must be greater than start after frame rounding".into());
            }
            Ok(vec![patch_wav(input, info, start.min(total), end)?])
        }
        "split" => {
            let mut points = options.points.clone().ok_or("split requires points")?;
            points.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mut result = Vec::new();
            let mut previous = 0usize;
            for point in points
                .into_iter()
                .chain(std::iter::once(total as f64 / info.sample_rate as f64))
            {
                let next = frame_at(point).min(total);
                if next < previous {
                    return Err("split points must be increasing".into());
                }
                result.push(patch_wav(input, info, previous, next)?);
                previous = next;
            }
            Ok(result)
        }
        "merge" => {
            let inputs = options
                .inputs
                .as_deref()
                .ok_or("merge requires at least one additional input")?;
            let mut data = input[info.data_offset..info.data_offset + info.data_len].to_vec();
            for encoded in inputs {
                let next_bytes = STANDARD
                    .decode(encoded)
                    .map_err(|e| format!("invalid merge input base64: {e}"))?;
                let next = parse_wav(&next_bytes)?;
                if next.channels != info.channels
                    || next.sample_rate != info.sample_rate
                    || next.block_align != info.block_align
                    || next.bits_per_sample != info.bits_per_sample
                    || next.audio_format != info.audio_format
                {
                    return Err("merge requires compatible WAV codec, sample rate, channels, and stream parameters".into());
                }
                data.extend_from_slice(
                    &next_bytes[next.data_offset..next.data_offset + next.data_len],
                );
            }
            let mut merged = input[..info.data_offset].to_vec();
            merged.extend_from_slice(&data);
            merged.extend_from_slice(&input[info.data_offset + info.data_len..]);
            if merged.len() > u32::MAX as usize || data.len() > u32::MAX as usize {
                return Err("merged WAV is too large".into());
            }
            let merged_size = merged.len() as u32;
            merged[4..8].copy_from_slice(&merged_size.saturating_sub(8).to_le_bytes());
            merged[info.data_offset - 4..info.data_offset]
                .copy_from_slice(&(data.len() as u32).to_le_bytes());
            Ok(vec![merged])
        }
        _ => Err("unsupported WAV packet operation".into()),
    }
}

fn packet_copy_mp3(
    input: &[u8],
    operation: &str,
    options: &Options,
) -> Result<Vec<Vec<u8>>, String> {
    let (prefix_end, frames_end, frames) = parse_mp3(input)?;
    let first = frames[0];
    let total_samples: usize = frames.iter().map(|f| f.samples).sum();
    let frame_at = |seconds: f64| -> usize {
        ((seconds.max(0.0) * first.sample_rate as f64) / first.samples as f64).round() as usize
    };
    let make = |from: usize, to: usize| -> Vec<u8> {
        let mut out = input[..prefix_end].to_vec();
        for frame in &frames[from..to] {
            out.extend_from_slice(&input[frame.start..frame.end]);
        }
        out
    };
    match operation {
        "trim" => {
            let from = frame_at(options.start.ok_or("trim requires start")?).min(frames.len());
            let to = frame_at(options.end.ok_or("trim requires end")?).min(frames.len());
            if to <= from {
                return Err("trim end must be greater than start after frame rounding".into());
            }
            Ok(vec![make(from, to)])
        }
        "split" => {
            let mut points = options.points.clone().ok_or("split requires points")?;
            points.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mut result = Vec::new();
            let mut previous = 0usize;
            for point in points.into_iter().chain(std::iter::once(
                total_samples as f64 / first.sample_rate as f64,
            )) {
                let next = frame_at(point).min(frames.len());
                if next < previous {
                    return Err("split points must be increasing".into());
                }
                result.push(make(previous, next));
                previous = next;
            }
            Ok(result)
        }
        "merge" => {
            let inputs = options
                .inputs
                .as_deref()
                .ok_or("merge requires at least one additional input")?;
            let mut out = input[..prefix_end].to_vec();
            for frame in &frames {
                out.extend_from_slice(&input[frame.start..frame.end]);
            }
            for encoded in inputs {
                let next = STANDARD
                    .decode(encoded)
                    .map_err(|e| format!("invalid merge input base64: {e}"))?;
                let (next_prefix, _, next_frames) = parse_mp3(&next)?;
                let nf = next_frames[0];
                if nf.sample_rate != first.sample_rate
                    || nf.channels != first.channels
                    || nf.version != first.version
                    || nf.layer != first.layer
                    || nf.channel_mode != first.channel_mode
                {
                    return Err("merge requires compatible MP3 codec, sample rate, channels, and stream parameters".into());
                }
                for frame in &next_frames {
                    out.extend_from_slice(&next[frame.start..frame.end]);
                }
                let _ = next_prefix;
            }
            let _ = frames_end;
            Ok(vec![out])
        }
        _ => Err("unsupported MP3 packet operation".into()),
    }
}

fn read_ogg(input: &[u8]) -> Result<(u32, Vec<Vec<u8>>, u32, u16, Vec<OggAudioPacket>), String> {
    let mut reader = ogg::PacketReader::new(Cursor::new(input));
    let mut packets = Vec::new();
    while let Some(packet) = reader
        .read_packet()
        .map_err(|e| format!("invalid OGG stream: {e:?}"))?
    {
        packets.push(packet);
    }
    if packets.len() < 4
        || !packets[0].data.starts_with(b"\x01vorbis")
        || !packets[1].data.starts_with(b"\x03vorbis")
        || !packets[2].data.starts_with(b"\x05vorbis")
    {
        return Err("OGG stream is not Vorbis or is missing headers".into());
    }
    let serial = packets[0].stream_serial();
    let headers = packets[..3].iter().map(|p| p.data.clone()).collect();
    let sample_rate = u32::from_le_bytes([
        packets[0].data[12],
        packets[0].data[13],
        packets[0].data[14],
        packets[0].data[15],
    ]);
    let channels = packets[0].data[11] as u16;
    let mut audio = Vec::new();
    let mut previous = 0u64;
    for packet in packets.into_iter().skip(3) {
        let end = packet.absgp_page();
        let duration = end.saturating_sub(previous);
        previous = end;
        audio.push(OggAudioPacket {
            data: packet.data,
            duration,
        });
    }
    Ok((serial, headers, sample_rate, channels, audio))
}

fn write_ogg(
    serial: u32,
    headers: &[Vec<u8>],
    audio: &[OggAudioPacket],
) -> Result<Vec<u8>, String> {
    let mut output = Cursor::new(Vec::new());
    let mut writer = ogg::PacketWriter::new(&mut output);
    for (index, header) in headers.iter().enumerate() {
        let end = if index + 1 == headers.len() {
            ogg::PacketWriteEndInfo::EndPage
        } else {
            ogg::PacketWriteEndInfo::EndPage
        };
        writer
            .write_packet(header.clone(), serial, end, 0)
            .map_err(|e| e.to_string())?;
    }
    let mut granule = 0u64;
    for (index, packet) in audio.iter().enumerate() {
        granule = granule.saturating_add(packet.duration);
        let end = if index + 1 == audio.len() {
            ogg::PacketWriteEndInfo::EndStream
        } else {
            ogg::PacketWriteEndInfo::NormalPacket
        };
        writer
            .write_packet(packet.data.clone(), serial, end, granule)
            .map_err(|e| e.to_string())?;
    }
    Ok(output.into_inner())
}

fn skip_flac_utf8_number(cursor: &mut BitCursor<'_>) -> Result<(), String> {
    let first = cursor.read(8)? as u8;
    let extra = if first & 0x80 == 0 {
        0
    } else if first & 0xe0 == 0xc0 {
        1
    } else if first & 0xf0 == 0xe0 {
        2
    } else if first & 0xf8 == 0xf0 {
        3
    } else if first & 0xfc == 0xf8 {
        4
    } else if first & 0xfe == 0xfc {
        5
    } else {
        return Err("invalid FLAC UTF-8 frame number".into());
    };
    cursor.skip(extra * 8)
}

fn skip_flac_residual(
    cursor: &mut BitCursor<'_>,
    block_size: usize,
    warmup: usize,
) -> Result<(), String> {
    let coding = cursor.read(2)? as usize;
    let partition_order = cursor.read(4)? as usize;
    let partitions = 1usize << partition_order;
    if partitions == 0 {
        return Err("invalid FLAC residual partition order".into());
    }
    for partition in 0..partitions {
        let count =
            (block_size >> partition_order).saturating_sub(if partition == 0 { warmup } else { 0 });
        let parameter_bits = if coding == 0 {
            4
        } else if coding == 1 {
            5
        } else {
            return Err("reserved FLAC residual coding method".into());
        };
        let parameter = cursor.read(parameter_bits)? as usize;
        if parameter == ((1usize << parameter_bits) - 1) {
            let raw = cursor.read(5)? as usize;
            cursor.skip(count * raw)?;
        } else {
            for _ in 0..count {
                let quotient = cursor.unary()?;
                cursor.skip(parameter)?;
                let _ = quotient;
            }
        }
    }
    Ok(())
}

fn skip_flac_subframe(
    cursor: &mut BitCursor<'_>,
    block_size: usize,
    bits_per_sample: usize,
) -> Result<(), String> {
    if cursor.read(1)? != 0 {
        return Err("invalid FLAC subframe zero bit".into());
    }
    let kind = cursor.read(6)? as usize;
    let wasted = cursor.read(1)? != 0;
    let wasted_bits = if wasted { cursor.unary()? + 1 } else { 0 };
    let bps = bits_per_sample.saturating_sub(wasted_bits);
    match kind {
        0 => cursor.skip(bps),
        1 => cursor.skip(block_size * bps),
        8..=12 => {
            let order = kind - 8;
            cursor.skip(order * bps)?;
            skip_flac_residual(cursor, block_size, order)
        }
        32..=63 => {
            let order = kind - 31;
            cursor.skip(order * bps)?;
            let precision = cursor.read(4)? as usize + 1;
            if precision == 16 {
                return Err("invalid FLAC LPC precision".into());
            }
            cursor.skip(5 + order * precision)?;
            skip_flac_residual(cursor, block_size, order)
        }
        _ => Err("reserved FLAC subframe type".into()),
    }
}

fn parse_flac_frame(
    input: &[u8],
    start: usize,
    default_bps: usize,
    default_channels: usize,
) -> Result<(usize, usize), String> {
    let mut cursor = BitCursor::new(input, start * 8);
    if cursor.read(14)? != 0x3ffe {
        return Err("FLAC frame sync not found".into());
    }
    cursor.skip(1)?;
    let blocking = cursor.read(1)?;
    let block_code = cursor.read(4)? as usize;
    let rate_code = cursor.read(4)? as usize;
    let channel_assignment = cursor.read(4)? as usize;
    let sample_code = cursor.read(3)? as usize;
    cursor.skip(1)?;
    let block_size = match block_code {
        1 => 192,
        2 => 576,
        3 => 1152,
        4 => 2304,
        5 => 4608,
        8 => 256,
        9 => 512,
        10 => 1024,
        11 => 2048,
        12 => 4096,
        13 => 8192,
        14 => 16384,
        15 => 32768,
        6 => cursor.read(8)? as usize + 1,
        7 => cursor.read(16)? as usize + 1,
        _ => return Err("invalid FLAC block size code".into()),
    };
    match rate_code {
        12 => cursor.skip(8)?,
        13 | 14 => cursor.skip(16)?,
        _ => {}
    }
    skip_flac_utf8_number(&mut cursor)?;
    if blocking == 0 {
        let _ = cursor.position();
    }
    cursor.skip(8)?; // frame-header CRC8
    let channels = if channel_assignment <= 7 {
        channel_assignment + 1
    } else {
        2
    };
    if channels == 0 || channels > 8 {
        return Err("invalid FLAC channel assignment".into());
    }
    let bps = match sample_code {
        0 => default_bps,
        1 => 8,
        2 => 12,
        4 => 16,
        5 => 20,
        6 => 24,
        _ => return Err("invalid FLAC sample size code".into()),
    };
    for channel in 0..channels {
        let channel_bps = if channel_assignment == 8 && channel == 1
            || channel_assignment == 9 && channel == 1
            || channel_assignment == 10 && channel == 1
        {
            bps + 1
        } else {
            bps
        };
        skip_flac_subframe(&mut cursor, block_size, channel_bps)?;
    }
    cursor.align();
    cursor.skip(16)?; // frame CRC16
    let end = (cursor.position() + 7) / 8;
    let _ = default_channels;
    Ok((end, block_size))
}

fn packet_copy_ogg(
    input: &[u8],
    operation: &str,
    options: &Options,
) -> Result<Vec<Vec<u8>>, String> {
    let (serial, headers, sample_rate, channels, audio) = read_ogg(input)?;
    let total: u64 = audio.iter().map(|packet| packet.duration).sum();
    let at = |seconds: f64| -> u64 { (seconds.max(0.0) * sample_rate as f64).floor() as u64 };
    let slice = |start: u64, end: u64| -> Result<Vec<u8>, String> {
        let mut selected = Vec::new();
        let mut cursor = 0u64;
        for packet in &audio {
            let packet_end = cursor.saturating_add(packet.duration);
            if packet_end > start && cursor < end {
                selected.push(packet.clone());
            }
            cursor = packet_end;
        }
        if selected.is_empty() {
            return Err("OGG time range does not contain a complete Vorbis packet".into());
        }
        write_ogg(serial, &headers, &selected)
    };
    match operation {
        "trim" => {
            let start = at(options.start.ok_or("trim requires start")?);
            let end = at(options.end.ok_or("trim requires end")?).min(total);
            if end <= start {
                return Err("trim end must be greater than start after packet rounding".into());
            }
            Ok(vec![slice(start, end)?])
        }
        "split" => {
            let mut points = options.points.clone().ok_or("split requires points")?;
            points.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mut result = Vec::new();
            let mut previous = 0u64;
            for point in points
                .into_iter()
                .chain(std::iter::once(total as f64 / sample_rate as f64))
            {
                let next = at(point).min(total);
                if next < previous {
                    return Err("split points must be increasing".into());
                }
                result.push(slice(previous, next)?);
                previous = next;
            }
            Ok(result)
        }
        "merge" => {
            let inputs = options
                .inputs
                .as_deref()
                .ok_or("merge requires at least one additional input")?;
            let mut combined = audio;
            for encoded in inputs {
                let next_bytes = STANDARD
                    .decode(encoded)
                    .map_err(|e| format!("invalid merge input base64: {e}"))?;
                let (next_serial, next_headers, next_rate, next_channels, next_audio) =
                    read_ogg(&next_bytes)?;
                if next_headers != headers || next_rate != sample_rate || next_channels != channels
                {
                    return Err("merge requires compatible OGG/Vorbis codec, headers, sample rate, channels, and stream parameters".into());
                }
                let _ = next_serial;
                combined.extend(next_audio);
            }
            Ok(vec![write_ogg(serial, &headers, &combined)?])
        }
        _ => Err("unsupported OGG packet operation".into()),
    }
}

fn read_flac(input: &[u8]) -> Result<(Vec<u8>, u32, u16, u8, Vec<FlacPacket>), String> {
    if input.len() < 8 || &input[0..4] != b"fLaC" {
        return Err("not a native FLAC stream".into());
    }
    let mut pos = 4usize;
    let mut streaminfo = None;
    loop {
        if pos.checked_add(4).ok_or("invalid FLAC metadata offset")? > input.len() {
            return Err("truncated FLAC metadata".into());
        }
        let last = input[pos] & 0x80 != 0;
        let kind = input[pos] & 0x7f;
        let size = ((input[pos + 1] as usize) << 16)
            | ((input[pos + 2] as usize) << 8)
            | input[pos + 3] as usize;
        let body = pos + 4;
        let end = body.checked_add(size).ok_or("FLAC metadata is too large")?;
        if end > input.len() {
            return Err("truncated FLAC metadata block".into());
        }
        if kind == 0 && size >= 18 {
            streaminfo = Some(input[body..end].to_vec());
        }
        pos = end;
        if last {
            break;
        }
    }
    let streaminfo = streaminfo.ok_or("FLAC STREAMINFO block not found")?;
    let sample_rate = ((streaminfo[10] as u32) << 12)
        | ((streaminfo[11] as u32) << 4)
        | ((streaminfo[12] as u32) >> 4);
    let channels = (((streaminfo[12] & 0x0e) >> 1) + 1) as u16;
    let bits_per_sample = (((streaminfo[12] as u8 & 1) << 4) | (streaminfo[13] >> 4)) + 1;
    let header_end = pos;
    let mut packets = Vec::new();
    let mut frame_pos = header_end;
    let total_samples = ((streaminfo[13] as u64 & 0x0f) << 32)
        | ((streaminfo[14] as u64) << 24)
        | ((streaminfo[15] as u64) << 16)
        | ((streaminfo[16] as u64) << 8)
        | streaminfo[17] as u64;
    while frame_pos + 2 <= input.len() {
        match parse_flac_frame(
            input,
            frame_pos,
            bits_per_sample as usize,
            channels as usize,
        ) {
            Ok((end, duration)) if end > frame_pos && end <= input.len() => {
                packets.push(FlacPacket {
                    data: input[frame_pos..end].to_vec(),
                    duration: duration as u64,
                });
                frame_pos = end;
            }
            Err(_) if !packets.is_empty() => {
                let used: u64 = packets.iter().map(|p| p.duration).sum();
                packets.push(FlacPacket {
                    data: input[frame_pos..].to_vec(),
                    duration: total_samples.saturating_sub(used),
                });
                frame_pos = input.len();
            }
            Err(e) => return Err(e),
            _ => return Err("invalid FLAC frame boundary".into()),
        }
    }
    if frame_pos != input.len() {
        return Err("trailing bytes after FLAC frames".into());
    }
    if packets.is_empty() {
        return Err("FLAC audio frames not found".into());
    }
    Ok((
        input[..header_end].to_vec(),
        sample_rate,
        channels,
        bits_per_sample,
        packets,
    ))
}

fn write_flac(header: &[u8], packets: &[FlacPacket]) -> Vec<u8> {
    let mut output = header.to_vec();
    let total: u64 = packets
        .iter()
        .map(|p| p.duration)
        .sum::<u64>()
        .min(0x0f_ffff_ffff);
    if output.len() >= 18 {
        output[13] = (output[13] & 0xf0) | ((total >> 32) as u8 & 0x0f);
        output[14] = (total >> 24) as u8;
        output[15] = (total >> 16) as u8;
        output[16] = (total >> 8) as u8;
        output[17] = total as u8;
    }
    // The stream content changed, so an input STREAMINFO MD5 is no longer
    // trustworthy. Zero means "unknown" in the native FLAC format.
    if output.len() >= 42 {
        output[26..42].fill(0);
    }
    for packet in packets {
        output.extend_from_slice(&packet.data);
    }
    output
}

fn packet_copy_flac(
    input: &[u8],
    operation: &str,
    options: &Options,
) -> Result<Vec<Vec<u8>>, String> {
    let (header, sample_rate, channels, bits_per_sample, packets) = read_flac(input)?;
    let total: u64 = packets.iter().map(|p| p.duration).sum();
    let at = |seconds: f64| -> u64 { (seconds.max(0.0) * sample_rate as f64).floor() as u64 };
    let slice = |start: u64, end: u64| -> Result<Vec<u8>, String> {
        let mut selected = Vec::new();
        let mut cursor = 0u64;
        for packet in &packets {
            let packet_end = cursor.saturating_add(packet.duration);
            if packet_end > start && cursor < end {
                selected.push(packet.clone());
            }
            cursor = packet_end;
        }
        if selected.is_empty() {
            return Err("FLAC time range does not contain a complete frame".into());
        }
        Ok(write_flac(&header, &selected))
    };
    match operation {
        "trim" => {
            let start = at(options.start.ok_or("trim requires start")?);
            let end = at(options.end.ok_or("trim requires end")?).min(total);
            if end <= start {
                return Err("trim end must be greater than start after frame rounding".into());
            }
            Ok(vec![slice(start, end)?])
        }
        "split" => {
            let mut points = options.points.clone().ok_or("split requires points")?;
            points.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mut result = Vec::new();
            let mut previous = 0u64;
            for point in points
                .into_iter()
                .chain(std::iter::once(total as f64 / sample_rate as f64))
            {
                let next = at(point).min(total);
                if next < previous {
                    return Err("split points must be increasing".into());
                }
                result.push(slice(previous, next)?);
                previous = next;
            }
            Ok(result)
        }
        "merge" => {
            let inputs = options
                .inputs
                .as_deref()
                .ok_or("merge requires at least one additional input")?;
            let mut combined = packets;
            for encoded in inputs {
                let next_bytes = STANDARD
                    .decode(encoded)
                    .map_err(|e| format!("invalid merge input base64: {e}"))?;
                let (next_header, next_rate, next_channels, next_bits, next_packets) =
                    read_flac(&next_bytes)?;
                if next_rate != sample_rate
                    || next_channels != channels
                    || next_bits != bits_per_sample
                    || next_header.len() < 18
                    || header.len() < 18
                    || next_header[8..18] != header[8..18]
                {
                    return Err("merge requires compatible FLAC codec, sample rate, channels, and stream parameters".into());
                }
                combined.extend(next_packets);
            }
            Ok(vec![write_flac(&header, &combined)])
        }
        _ => Err("unsupported FLAC packet operation".into()),
    }
}

fn detected_format(input: &[u8]) -> Option<&'static str> {
    if input.len() >= 12 && &input[0..4] == b"RIFF" && &input[8..12] == b"WAVE" {
        Some("wav")
    } else if input.starts_with(b"OggS") {
        Some("ogg")
    } else if input.starts_with(b"fLaC") {
        Some("flac")
    } else if input.starts_with(b"ID3")
        || (input.len() >= 2 && input[0] == 0xff && input[1] & 0xe0 == 0xe0)
    {
        Some("mp3")
    } else {
        None
    }
}

fn packet_copy(
    input: &[u8],
    operation: &str,
    options: &Options,
    format: &str,
) -> Result<Vec<Vec<u8>>, String> {
    match format {
        "wav" if detected_format(input) == Some("wav") => {
            packet_copy_wav(input, operation, options)
        }
        "mp3" if detected_format(input) == Some("mp3") => {
            packet_copy_mp3(input, operation, options)
        }
        "ogg" | "vorbis" if detected_format(input) == Some("ogg") => {
            packet_copy_ogg(input, operation, options)
        }
        "flac" if detected_format(input) == Some("flac") => {
            packet_copy_flac(input, operation, options)
        }
        _ => Err(format!(
            "{operation} packet-copy requires the output format to match the input container"
        )),
    }
}

fn decode(input: &[u8]) -> Result<Pcm, String> {
    if input.starts_with(b"fLaC") {
        return decode_flac_pcm(input);
    }
    let mut hint = Hint::new();
    if input.starts_with(b"fLaC") {
        hint.with_extension("flac");
    }
    if input.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        hint.with_extension("webm");
    }
    let source = MediaSourceStream::new(Box::new(Cursor::new(input)), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| format!("unsupported or invalid audio container: {e}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or("audio stream not found")?
        .clone();
    let spec = track
        .codec_params
        .as_ref()
        .ok_or("audio codec parameters are missing")?;
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder::<OpusAdapter>();
    let mut decoder = codecs
        .make_audio_decoder(
            spec.audio().ok_or("audio codec parameters are missing")?,
            &AudioDecoderOptions::default(),
        )
        .map_err(|e| format!("audio codec is not supported: {e}"))?;
    let channels = spec
        .audio()
        .ok_or("audio codec parameters are missing")?
        .channels
        .as_ref()
        .ok_or("audio channel count is missing")?
        .count() as u16;
    let sample_rate = spec
        .audio()
        .ok_or("audio codec parameters are missing")?
        .sample_rate
        .ok_or("audio sample rate is missing")?;
    let mut samples = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymphoniaError::ResetRequired) => return Err("decoder reset is required".into()),
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(e)) => return Err(format!("audio read failed: {e}")),
            Err(_) => break,
        };
        if packet.track_id != track.id {
            continue;
        }
        let decoded = decoder
            .decode(&packet)
            .map_err(|e| format!("audio decode failed: {e}"))?;
        let mut converted = vec![0.0f32; decoded.samples_interleaved()];
        decoded.copy_to_slice_interleaved(&mut converted);
        samples.extend_from_slice(&converted);
    }
    if samples.is_empty() {
        return Err("audio stream contains no samples".into());
    }
    Ok(Pcm {
        samples,
        sample_rate,
        channels,
    })
}

fn decode_flac_pcm(input: &[u8]) -> Result<Pcm, String> {
    let mut reader = claxon::FlacReader::new(Cursor::new(input))
        .map_err(|e| format!("FLAC decode failed: {e}"))?;
    let info = reader.streaminfo();
    let scale = 2f32.powi(info.bits_per_sample as i32 - 1);
    let mut samples = Vec::new();
    for sample in reader.samples() {
        samples.push(sample.map_err(|e| format!("FLAC sample decode failed: {e}"))? as f32 / scale);
    }
    if samples.is_empty() {
        return Err("FLAC stream contains no samples".into());
    }
    Ok(Pcm {
        samples,
        sample_rate: info.sample_rate,
        channels: info.channels as u16,
    })
}

fn encode_wav(pcm: &Pcm) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    let spec = hound::WavSpec {
        channels: pcm.channels,
        sample_rate: pcm.sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::new(&mut out, spec).map_err(|e| e.to_string())?;
    for &sample in &pcm.samples {
        writer
            .write_sample((sample.clamp(-1.0, 1.0) * 32767.0) as i16)
            .map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

fn encode_flac(pcm: &Pcm) -> Result<Vec<u8>, String> {
    let samples: Vec<i32> = pcm
        .samples
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i32)
        .collect();
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|e| format!("FLAC config: {e:?}"))?;
    let source = flacenc::source::MemSource::from_samples(
        &samples,
        pcm.channels as usize,
        16,
        pcm.sample_rate as usize,
    );
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| format!("FLAC encode: {e:?}"))?;
    let mut sink = ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| format!("FLAC write: {e:?}"))?;
    Ok(sink.as_slice().to_vec())
}

fn encode_mp3(pcm: &Pcm, bitrate: u32) -> Result<Vec<u8>, String> {
    let mut encoder = rusty_mp3::Mp3Encoder::new(rusty_mp3::Mp3EncoderConfig {
        bitrate_kbps: bitrate,
        vbr_quality: None,
    });
    encoder
        .push_pcm_f32(&pcm.samples, pcm.channels, pcm.sample_rate)
        .map_err(|e| e.to_string())?;
    encoder.finish();
    let mut out = Vec::new();
    loop {
        match encoder.next_packet() {
            Ok(packet) => out.extend(packet),
            Err(rusty_mp3::Error::Eof) => break,
            Err(rusty_mp3::Error::Again) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(out)
}

fn encode_ogg(pcm: &Pcm, bitrate: u32) -> Result<Vec<u8>, String> {
    // The bundled Vorbis setup profile is stereo-only. Encode mono input as
    // dual-mono instead of emitting a mono identification header with stereo
    // coupling metadata, which produces an invalid Vorbis setup section.
    let encode_pcm = if pcm.channels == 1 {
        let samples = pcm
            .samples
            .iter()
            .flat_map(|sample| [*sample, *sample])
            .collect();
        Pcm {
            samples,
            sample_rate: pcm.sample_rate,
            channels: 2,
        }
    } else if pcm.channels == 2 {
        pcm.clone()
    } else {
        return Err("OGG/Vorbis output supports mono or stereo audio".into());
    };
    let mut encoder = rusty_vorbis::VorbisEncoder::new(rusty_vorbis::VorbisEncoderConfig {
        bitrate_bps: (bitrate.max(1) * 1000) as i32,
        quality: rusty_vorbis::quality01_from_vorbis_q(4.0),
    });
    encoder
        .push_pcm_f32(
            &encode_pcm.samples,
            encode_pcm.channels,
            encode_pcm.sample_rate,
        )
        .map_err(|e| e.to_string())?;
    encoder.finish();
    let mut out = Cursor::new(Vec::new());
    let mut writer = ogg::PacketWriter::new(&mut out);
    let serial = 1u32;
    let mut pending = None;
    loop {
        match encoder.next_packet() {
            Ok(packet) => {
                if let Some(previous) = pending.replace(packet) {
                    let end = if previous.duration == 0 {
                        ogg::PacketWriteEndInfo::EndPage
                    } else {
                        ogg::PacketWriteEndInfo::NormalPacket
                    };
                    writer
                        .write_packet(previous.data, serial, end, previous.pts.max(0) as u64)
                        .map_err(|e| e.to_string())?;
                }
            }
            Err(rusty_vorbis::Error::Eof) => break,
            Err(rusty_vorbis::Error::Again) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    if let Some(last) = pending {
        writer
            .write_packet(
                last.data,
                serial,
                ogg::PacketWriteEndInfo::EndStream,
                last.pts.max(0) as u64,
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(out.into_inner())
}

fn encode(pcm: &Pcm, format: &str, bitrate: Option<u32>) -> Result<Vec<u8>, String> {
    match format.to_ascii_lowercase().as_str() {
        "wav" => {
            if bitrate.is_some() {
                return Err("target bitrate is not valid for WAV".into());
            }
            encode_wav(pcm)
        }
        "flac" => {
            if bitrate.is_some() {
                return Err("target bitrate is not valid for FLAC".into());
            }
            encode_flac(pcm)
        }
        "mp3" => encode_mp3(pcm, bitrate.unwrap_or(128)),
        "ogg" | "vorbis" => encode_ogg(pcm, bitrate.unwrap_or(128)),
        other => Err(format!(
            "unsupported output format: {other}; use wav, mp3, ogg, or flac"
        )),
    }
}

fn apply_operation(mut pcm: Pcm, operation: &str, options: &Options) -> Result<Vec<Pcm>, String> {
    let rate = pcm.sample_rate as f64;
    let channels = pcm.channels as usize;
    match operation {
        "trim" => {
            let start = options.start.ok_or("trim requires start")?.max(0.0);
            let end = options.end.ok_or("trim requires end")?;
            if end <= start {
                return Err("trim end must be greater than start".into());
            }
            let a = (start * rate) as usize * channels;
            let b = ((end * rate) as usize * channels).min(pcm.samples.len());
            pcm.samples = pcm.samples[a.min(b)..b].to_vec();
            Ok(vec![pcm])
        }
        "split" => {
            let mut result = Vec::new();
            let mut previous = 0usize;
            let mut points = options.points.clone().ok_or("split requires points")?;
            points.sort_by(|a, b| a.partial_cmp(b).unwrap());
            for point in points.into_iter().chain(std::iter::once(
                pcm.samples.len() as f64 / (rate * channels as f64),
            )) {
                let next = ((point.max(0.0) * rate) as usize * channels).min(pcm.samples.len());
                if next < previous {
                    return Err("split points must be increasing".into());
                }
                result.push(Pcm {
                    samples: pcm.samples[previous..next].to_vec(),
                    sample_rate: pcm.sample_rate,
                    channels: pcm.channels,
                });
                previous = next;
            }
            Ok(result)
        }
        "setVolume" | "set_volume" => {
            let db = options.gain_db.ok_or("setVolume requires gainDb")?;
            let gain = 10f32.powf(db as f32 / 20.0);
            for s in &mut pcm.samples {
                *s = (*s * gain).clamp(-1.0, 1.0);
            }
            Ok(vec![pcm])
        }
        "fadeIn" | "fade_in" => {
            let n = ((options.duration.ok_or("fadeIn requires duration")?.max(0.0) * rate)
                as usize)
                .min(pcm.samples.len() / channels);
            for i in 0..n {
                let gain = i as f32 / n.max(1) as f32;
                for c in 0..channels {
                    pcm.samples[i * channels + c] *= gain;
                }
            }
            Ok(vec![pcm])
        }
        "fadeOut" | "fade_out" => {
            let n = ((options
                .duration
                .ok_or("fadeOut requires duration")?
                .max(0.0)
                * rate) as usize)
                .min(pcm.samples.len() / channels);
            let total = pcm.samples.len() / channels;
            for i in 0..n {
                let gain = (n - i) as f32 / n.max(1) as f32;
                for c in 0..channels {
                    pcm.samples[(total - n + i) * channels + c] *= gain;
                }
            }
            Ok(vec![pcm])
        }
        "removeSilence" | "remove_silence" => {
            let (threshold, preset) = match options.preset.as_deref().unwrap_or("normal") {
                "conservative" => (-45.0, "conservative"),
                "normal" => (-35.0, "normal"),
                "aggressive" => (-25.0, "aggressive"),
                x => return Err(format!("unknown silence preset: {x}")),
            };
            let min = ((0.5 * rate) as usize).max(1);
            let mut keep = Vec::new();
            let mut silent = 0usize;
            for frame in pcm.samples.chunks(channels) {
                let peak = frame.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
                if 20.0 * peak.max(1e-9).log10() < threshold {
                    silent += 1;
                } else {
                    if silent < min {
                        keep.extend(std::iter::repeat(0.0).take(silent * channels));
                    }
                    silent = 0;
                    keep.extend_from_slice(frame);
                }
            }
            if silent < min {
                keep.extend(std::iter::repeat(0.0).take(silent * channels));
            }
            pcm.samples = keep;
            let _ = preset;
            Ok(vec![pcm])
        }
        "compress" | "setBitrate" | "set_bitrate" | "convert" | "extractAudio"
        | "extract_audio" | "merge" => Ok(vec![pcm]),
        other => Err(format!("unsupported operation: {other}")),
    }
}

fn output_value(bytes: Vec<u8>, output_type: Option<&str>) -> JsValue {
    if output_type.unwrap_or("bytes") == "base64" {
        JsValue::from_str(&STANDARD.encode(bytes))
    } else {
        Uint8Array::from(bytes.as_slice()).into()
    }
}

#[wasm_bindgen]
pub fn process_audio(
    input: &[u8],
    operation: &str,
    options_json: &str,
) -> Result<JsValue, JsValue> {
    let options: Options = serde_json::from_str(options_json).map_err(error)?;
    let packet_operation = matches!(operation, "split" | "trim" | "merge");
    let detected = detected_format(input);
    let format = if let Some(format) = options.format.as_deref() {
        format
    } else if packet_operation && detected.is_some() {
        detected.expect("detected format was checked")
    } else {
        "wav"
    };
    if matches!(operation, "compress" | "setBitrate" | "set_bitrate")
        && !matches!(format, "mp3" | "ogg" | "vorbis")
    {
        return Err(error(
            "compress and setBitrate require MP3 or OGG/Vorbis output",
        ));
    }
    if matches!(operation, "compress" | "setBitrate" | "set_bitrate")
        && options
            .target_bitrate_kbps
            .or(options.bitrate_kbps)
            .is_none()
    {
        return Err(error("compress and setBitrate require targetBitrateKbps"));
    }
    if packet_operation {
        // Packet-copy is lossless and fast when the input container and
        // requested output are compatible. For other valid audio/video
        // inputs, continue through the accurate PCM path below so trim,
        // split, and merge also work for decoded formats such as AAC, 24-bit
        // WAV, MP4, and WebM.
        if let Ok(outputs) = packet_copy(input, operation, &options, &format.to_ascii_lowercase()) {
            if operation == "split" {
                let result = Array::new();
                for bytes in outputs {
                    result.push(&output_value(bytes, options.output_type.as_deref()));
                }
                return Ok(result.into());
            }
            return Ok(output_value(
                outputs
                    .into_iter()
                    .next()
                    .ok_or_else(|| error("packet operation produced no output"))?,
                options.output_type.as_deref(),
            ));
        }
    }
    let mut pcm = decode(input).map_err(error)?;
    if operation == "merge" {
        let inputs = options
            .inputs
            .as_deref()
            .ok_or_else(|| error("merge requires at least one additional input"))?;
        for encoded in inputs {
            let next = decode(&STANDARD.decode(encoded).map_err(error)?).map_err(error)?;
            if next.sample_rate != pcm.sample_rate || next.channels != pcm.channels {
                return Err(error(
                    "merge requires compatible container, codec, sample rate, channels, and stream parameters",
                ));
            }
            pcm.samples.extend(next.samples);
        }
    }
    let bitrate = options.target_bitrate_kbps.or(options.bitrate_kbps);
    let outputs = apply_operation(pcm, operation, &options).map_err(error)?;
    if outputs.len() == 1 {
        return encode(&outputs[0], format, bitrate)
            .map(|b| output_value(b, options.output_type.as_deref()))
            .map_err(error);
    }
    let result = Array::new();
    for pcm in outputs {
        result.push(&output_value(
            encode(&pcm, format, bitrate).map_err(error)?,
            options.output_type.as_deref(),
        ));
    }
    Ok(result.into())
}

/// Collects browser stream chunks in WASM memory and runs the existing
/// operation when the stream is finished. This is the transport-level stream
/// API; codec-level incremental decoding/encoding is a separate step.
#[wasm_bindgen]
pub struct AudioStreamProcessor {
    input: Vec<u8>,
    operation: String,
    options_json: String,
}

#[wasm_bindgen]
impl AudioStreamProcessor {
    #[wasm_bindgen(constructor)]
    pub fn new(operation: String, options_json: String) -> Self {
        Self {
            input: Vec::new(),
            operation,
            options_json,
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<(), JsValue> {
        self.input
            .try_reserve(chunk.len())
            .map_err(|_| error("audio stream is too large for available WASM memory"))?;
        self.input.extend_from_slice(chunk);
        Ok(())
    }

    pub fn finish(self) -> Result<JsValue, JsValue> {
        process_audio(&self.input, &self.operation, &self.options_json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64_round_trip_works() {
        let x = b"audio bytes";
        assert_eq!(base64_to_bytes(&bytes_to_base64(x)).unwrap(), x);
    }
    #[test]
    fn gain_is_db() {
        assert!((10f32.powf(6.0 / 20.0) - 1.995).abs() < 0.01);
    }
    #[test]
    fn flac_encoder_is_decodable() {
        let pcm = Pcm {
            samples: (0..44100)
                .flat_map(|i| {
                    let x = (i as f32 / 12.0).sin() * 0.3;
                    [x, x]
                })
                .collect(),
            sample_rate: 44100,
            channels: 2,
        };
        let bytes = encode_flac(&pcm).unwrap();
        assert!(
            decode(&bytes).is_ok(),
            "{} bytes: {:?}",
            bytes.len(),
            decode(&bytes).err()
        );
        assert!(
            read_flac(&bytes).is_ok(),
            "packet parser failed: {:?}",
            read_flac(&bytes).err()
        );
    }

    #[test]
    fn mono_ogg_encoder_output_is_decodable() {
        let pcm = Pcm {
            samples: (0..4410).map(|i| (i as f32 / 12.0).sin() * 0.3).collect(),
            sample_rate: 44100,
            channels: 1,
        };
        let bytes = encode_ogg(&pcm, 128).unwrap();
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.channels, 2);
        assert_eq!(decoded.sample_rate, pcm.sample_rate);
        assert!(!decoded.samples.is_empty());
    }
}
