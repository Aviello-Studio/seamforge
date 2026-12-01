/* tslint:disable */
/* eslint-disable */

export class SeamForgeEngine {
    free(): void;
    [Symbol.dispose](): void;
    analyze_loops(config_json: string | null | undefined, on_progress: Function): string;
    apply_trim(start_sec: number, end_sec: number): string;
    cancel_trim(): void;
    clear_audio(): void;
    export_wav_bytes(format_str: string): Uint8Array;
    get_rendered_loop_channel(channel_idx: number): Float32Array;
    get_rendered_loop_meta(): string;
    load_pcm(planar_samples: Float32Array | number[], num_channels: number, sample_rate: number, file_name: string, file_path: string, format_label: string, bit_depth?: number | null): string;
    constructor();
    snap_to_zero_crossing(time_sec: number, is_end: boolean): number;
    update_loop_params(start_sec: number, end_sec: number, crossfade_ms: number, curve_str: string): string;
}

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_seamforgeengine_free: (a: number, b: number) => void;
    readonly seamforgeengine_analyze_loops: (a: number, b: number, c: number, d: any) => [number, number, number, number];
    readonly seamforgeengine_apply_trim: (a: number, b: number, c: number) => [number, number, number, number];
    readonly seamforgeengine_cancel_trim: (a: number) => void;
    readonly seamforgeengine_clear_audio: (a: number) => void;
    readonly seamforgeengine_export_wav_bytes: (a: number, b: number, c: number) => [number, number, number, number];
    readonly seamforgeengine_get_rendered_loop_channel: (a: number, b: number) => [number, number, number, number];
    readonly seamforgeengine_get_rendered_loop_meta: (a: number) => [number, number, number, number];
    readonly seamforgeengine_load_pcm: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number, k: number, l: number) => [number, number, number, number];
    readonly seamforgeengine_new: () => number;
    readonly seamforgeengine_snap_to_zero_crossing: (a: number, b: number, c: number) => [number, number, number];
    readonly seamforgeengine_update_loop_params: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number, number];
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __externref_table_dealloc: (a: number) => void;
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
