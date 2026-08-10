import init, * as wasm from "../pkg/wasm_audio_tool.js";

let ready;
export async function initialize(source) {
  ready ??= init(source);
  await ready;
  return api;
}

function base64ToBytes(value) {
  const binary = atob(value);
  return Uint8Array.from(binary, character => character.charCodeAt(0));
}

function bytesToBase64(bytes) {
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  return btoa(binary);
}

function normalizeInput(input) {
  if (typeof input === "string") return base64ToBytes(input);
  if (input instanceof Uint8Array) return input;
  if (input instanceof ArrayBuffer) return new Uint8Array(input);
  throw new TypeError("input audio must be Uint8Array, ArrayBuffer, or base64 text");
}

function optionsJson(options = {}) {
  const result = { ...options };
  if ("outputType" in result) { result.output_type = result.outputType; delete result.outputType; }
  if ("gainDb" in result) { result.gain_db = result.gainDb; delete result.gainDb; }
  if ("targetBitrateKbps" in result) { result.target_bitrate_kbps = result.targetBitrateKbps; delete result.targetBitrateKbps; }
  if ("bitrateKbps" in result) { result.bitrate_kbps = result.bitrateKbps; delete result.bitrateKbps; }
  if (Array.isArray(result.inputs)) result.inputs = result.inputs.map(normalizeInput).map(bytesToBase64);
  return JSON.stringify(result);
}

async function run(input, operation, options) {
  await ready;
  let actualInput = input;
  let actualOptions = options ?? {};
  if (operation === "merge" && Array.isArray(input)) {
    if (input.length < 2) throw new TypeError("merge requires at least two audio inputs");
    actualInput = input[0];
    actualOptions = { ...actualOptions, inputs: input.slice(1) };
  }
  const result = wasm.process_audio(normalizeInput(actualInput), operation, optionsJson(actualOptions));
  if (Array.isArray(result)) return result;
  return result;
}

function isReadableStream(value) {
  return typeof ReadableStream !== "undefined" && value instanceof ReadableStream;
}

function outputStream(bytes) {
  const chunkSize = 1024 * 1024;
  return new ReadableStream({
    start(controller) {
      for (let offset = 0; offset < bytes.length; offset += chunkSize) {
        controller.enqueue(bytes.subarray(offset, Math.min(offset + chunkSize, bytes.length)));
      }
      controller.close();
    },
  });
}

async function runStream(input, operation, options) {
  await ready;
  if (!isReadableStream(input)) {
    throw new TypeError(`${operation}Stream requires a browser ReadableStream<Uint8Array>`);
  }

  const actualOptions = options ?? {};
  if (actualOptions.outputType === "base64" || actualOptions.output_type === "base64") {
    throw new TypeError(`${operation}Stream only supports outputType: bytes`);
  }
  const processor = new wasm.AudioStreamProcessor(operation, optionsJson(actualOptions));
  const reader = input.getReader();
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      if (!(value instanceof Uint8Array)) {
        throw new TypeError(`${operation}Stream input chunks must be Uint8Array`);
      }
      processor.push(value);
    }
  } catch (cause) {
    processor.free();
    throw cause;
  } finally {
    reader.releaseLock();
  }

  const result = processor.finish();
  if (Array.isArray(result)) return result.map(outputStream);
  return outputStream(result);
}

export const split = (input, options) => run(input, "split", options);
export const merge = (input, options) => run(input, "merge", options);
export const trim = (input, options) => run(input, "trim", options);
export const compress = (input, options) => run(input, "compress", options);
export const setVolume = (input, options) => run(input, "setVolume", options);
export const fadeIn = (input, options) => run(input, "fadeIn", options);
export const fadeOut = (input, options) => run(input, "fadeOut", options);
export const setBitrate = (input, options) => run(input, "setBitrate", options);
export const removeSilence = (input, options) => run(input, "removeSilence", options);
export const extractAudio = (input, options) => run(input, "extractAudio", options);
export const convert = (input, options) => run(input, "convert", options);

export const splitStream = (input, options) => runStream(input, "split", options);
export const mergeStream = (input, options) => runStream(input, "merge", options);
export const trimStream = (input, options) => runStream(input, "trim", options);
export const compressStream = (input, options) => runStream(input, "compress", options);
export const setVolumeStream = (input, options) => runStream(input, "setVolume", options);
export const fadeInStream = (input, options) => runStream(input, "fadeIn", options);
export const fadeOutStream = (input, options) => runStream(input, "fadeOut", options);
export const setBitrateStream = (input, options) => runStream(input, "setBitrate", options);
export const removeSilenceStream = (input, options) => runStream(input, "removeSilence", options);
export const extractAudioStream = (input, options) => runStream(input, "extractAudio", options);
export const convertStream = (input, options) => runStream(input, "convert", options);

export { base64ToBytes, bytesToBase64 };
export const api = {
  split, merge, trim, compress, setVolume, fadeIn, fadeOut, setBitrate,
  removeSilence, extractAudio, convert, splitStream, mergeStream, trimStream,
  compressStream, setVolumeStream, fadeInStream, fadeOutStream, setBitrateStream,
  removeSilenceStream, extractAudioStream, convertStream,
};
