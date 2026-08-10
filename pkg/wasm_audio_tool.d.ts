/* tslint:disable */
/* eslint-disable */

/**
 * Collects browser stream chunks in WASM memory and runs the existing
 * operation when the stream is finished. This is the transport-level stream
 * API; codec-level incremental decoding/encoding is a separate step.
 */
export class AudioStreamProcessor {
    free(): void;
    [Symbol.dispose](): void;
    finish(): any;
    constructor(operation: string, options_json: string);
    push(chunk: Uint8Array): void;
}

export enum ProcessingMode {
    Copy = 0,
    Accurate = 1,
}

export function base64_to_bytes(value: string): Uint8Array;

export function bytes_to_base64(value: Uint8Array): string;

export function process_audio(input: Uint8Array, operation: string, options_json: string): any;

export function version(): string;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_audiostreamprocessor_free: (a: number, b: number) => void;
    readonly audiostreamprocessor_finish: (a: number) => [number, number, number];
    readonly audiostreamprocessor_new: (a: number, b: number, c: number, d: number) => number;
    readonly audiostreamprocessor_push: (a: number, b: number, c: number) => [number, number];
    readonly base64_to_bytes: (a: number, b: number) => [number, number, number, number];
    readonly bytes_to_base64: (a: number, b: number) => [number, number];
    readonly process_audio: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number];
    readonly version: () => [number, number];
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
