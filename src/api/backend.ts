import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { open, save } from '@tauri-apps/plugin-dialog'
import { DEFAULT_AUDITION_LEAD_SEC } from '../lib/analysis'
import type {
  AnalysisConfig,
  AnalysisProgressEvent,
  AnalysisResult,
  AudioSummary,
  BackendErrorKind,
  CrossfadeCurve,
  ExportMode,
  ExportResult,
  FullLoopConfig,
  FullLoopRenderParams,
  FullTrackLoopResult,
  MashupAnalysisResult,
  MashupConfig,
  MashupPreviewData,
  MashupRenderParams,
  PlaybackState,
  SeamPreviewData,
  TransitionAnalysisResult,
  TransitionConfig,
  TransitionPreviewData,
  TransitionRenderParams,
  WavFormat,
} from './types'

const BACKEND_ERROR_KINDS: ReadonlySet<string> = new Set<BackendErrorKind>([
  'io',
  'decode',
  'noAudioLoaded',
  'noLoopRendered',
  'invalidParams',
  'audioDevice',
  'cancelled',
  'internal',
])

function isBackendErrorKind(value: string): value is BackendErrorKind {
  return BACKEND_ERROR_KINDS.has(value)
}

export interface ParsedBackendError {
  kind: BackendErrorKind | null
  message: string
}

export function parseBackendError(err: unknown): ParsedBackendError {
  if (typeof err === 'string') {
    return { kind: null, message: err }
  }
  if (err instanceof Error) {
    return { kind: null, message: err.message || err.name }
  }
  if (err !== null && typeof err === 'object') {
    const record = err as Record<string, unknown>
    const kind =
      typeof record.kind === 'string' && isBackendErrorKind(record.kind) ? record.kind : null
    if (typeof record.message === 'string') {
      return { kind, message: record.message }
    }
    if (kind !== null) {
      return { kind, message: kind }
    }
    try {
      const serialized = JSON.stringify(err)
      if (serialized && serialized !== '{}') {
        return { kind: null, message: serialized }
      }
    } catch {
      // Fall through when an error object is not JSON-serializable.
    }
    return { kind: null, message: 'Unknown error' }
  }
  if (err == null) {
    return { kind: null, message: '' }
  }
  return { kind: null, message: String(err) }
}

const AUDIO_EXTENSIONS = ['wav', 'flac', 'mp3', 'ogg', 'm4a', 'aac', 'aiff', 'aif', 'opus', 'wma']
const VIDEO_EXTENSIONS = ['mp4', 'mov', 'mkv', 'webm', 'avi', 'wmv', 'm4v', '3gp', 'mpeg', 'mpg']
const MEDIA_EXTENSIONS = [...AUDIO_EXTENSIONS, ...VIDEO_EXTENSIONS]
export const SUPPORTED_MEDIA_HINT =
  'WAV, FLAC, MP3, OGG, M4A, AAC, AIFF, Opus, WMA · MP4, MOV, MKV, WebM, AVI, WMV, M4V, 3GP, MPEG'

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

// SeamForge is a desktop app: every backend operation must fail loudly outside the Tauri
// runtime instead of silently no-oping, so UI states stay honest in unexpected contexts.
function requireTauriRuntime(operation: string): void {
  if (!isTauriRuntime()) {
    throw new Error(`SeamForge requires the desktop runtime for ${operation}`)
  }
}

export function isSupportedAudioPath(path: string): boolean {
  const lower = path.toLowerCase()
  return MEDIA_EXTENSIONS.some((ext) => lower.endsWith(`.${ext}`))
}

export function isVideoPath(path: string): boolean {
  const lower = path.toLowerCase()
  return VIDEO_EXTENSIONS.some((ext) => lower.endsWith(`.${ext}`))
}

export interface PickAudioFileLabels {
  title?: string
  allMediaFilter?: string
  audioFilter?: string
  videoFilter?: string
}

export interface PickSaveWavLabels {
  title?: string
  wavFilter?: string
}

export async function pickAudioFile(labels?: PickAudioFileLabels): Promise<string | null> {
  requireTauriRuntime('file picking')
  const result = await open({
    multiple: false,
    title: labels?.title ?? 'Open audio or video file',
    filters: [
      { name: labels?.allMediaFilter ?? 'Audio & Video', extensions: MEDIA_EXTENSIONS },
      { name: labels?.audioFilter ?? 'Audio files', extensions: AUDIO_EXTENSIONS },
      { name: labels?.videoFilter ?? 'Video files (extract audio)', extensions: VIDEO_EXTENSIONS },
    ],
  })
  return typeof result === 'string' ? result : null
}

export async function pickSaveWavPath(
  defaultName: string,
  labels?: PickSaveWavLabels,
): Promise<string | null> {
  requireTauriRuntime('save dialog')
  return save({
    title: labels?.title ?? 'Export seamless WAV loop',
    defaultPath: defaultName,
    filters: [{ name: labels?.wavFilter ?? 'WAV Audio', extensions: ['wav'] }],
  })
}

export async function loadAudio(path: string): Promise<AudioSummary> {
  requireTauriRuntime('loading audio')
  return invoke<AudioSummary>('load_audio', { path })
}

export async function applyTrim(startSec: number, endSec: number): Promise<AudioSummary> {
  requireTauriRuntime('trimming audio')
  return invoke<AudioSummary>('apply_trim', { startSec, endSec })
}

export async function cancelTrim(): Promise<void> {
  requireTauriRuntime('canceling trim')
  return invoke<void>('cancel_trim')
}

export async function clearAudio(): Promise<void> {
  requireTauriRuntime('clearing audio')
  return invoke<void>('clear_audio')
}

export async function analyzeLoops(config?: AnalysisConfig): Promise<AnalysisResult> {
  requireTauriRuntime('analyzing loops')
  return invoke<AnalysisResult>('analyze_loops', { config: config ?? null })
}

export async function cancelAnalysis(): Promise<void> {
  requireTauriRuntime('canceling analysis')
  return invoke<void>('cancel_analysis')
}

export async function updateLoopParams(
  startSec: number,
  endSec: number,
  crossfadeMs: number,
  curve: CrossfadeCurve,
): Promise<SeamPreviewData> {
  requireTauriRuntime('rendering loop')
  return invoke<SeamPreviewData>('update_loop_params', {
    startSec,
    endSec,
    crossfadeMs,
    curve,
  })
}

// Lightweight seam-metrics-only sync used while dragging boundaries: the backend computes the
// preview without committing a loop render, so dragging stays cheap. A full render is required
// before playback starts (see useLoopSession's seam-sync-pending flag).
export async function previewSeamParams(
  startSec: number,
  endSec: number,
  crossfadeMs: number,
  curve: CrossfadeCurve,
): Promise<SeamPreviewData> {
  requireTauriRuntime('seam preview')
  return invoke<SeamPreviewData>('preview_seam_params', {
    startSec,
    endSec,
    crossfadeMs,
    curve,
  })
}

export async function snapToZeroCrossing(timeSec: number, isEnd: boolean): Promise<number> {
  requireTauriRuntime('snapping to zero crossing')
  return invoke<number>('snap_to_zero_crossing', { timeSec, isEnd })
}

export async function playLoop(startFromSec?: number | null): Promise<PlaybackState> {
  requireTauriRuntime('playback')
  return invoke<PlaybackState>('play_loop', { startFromSec: startFromSec ?? null })
}

export async function auditionSeam(leadSeconds = DEFAULT_AUDITION_LEAD_SEC): Promise<PlaybackState> {
  requireTauriRuntime('seam audition')
  return invoke<PlaybackState>('audition_seam', { leadSeconds })
}

export async function playTrimPreview(
  startSec: number,
  endSec: number,
  fromSec?: number | null,
): Promise<PlaybackState> {
  requireTauriRuntime('trim preview playback')
  return invoke<PlaybackState>('play_trim_preview', {
    startSec,
    endSec,
    fromSec: fromSec ?? null,
  })
}

export async function pausePlayback(): Promise<PlaybackState> {
  requireTauriRuntime('playback')
  return invoke<PlaybackState>('pause_playback')
}

export async function seekPlayback(positionSec: number): Promise<PlaybackState> {
  requireTauriRuntime('playback seek')
  return invoke<PlaybackState>('seek_playback', { positionSec })
}

export async function getPlaybackState(): Promise<PlaybackState> {
  requireTauriRuntime('playback state')
  return invoke<PlaybackState>('get_playback_state')
}

export async function setPlaybackVolume(volume: number): Promise<number> {
  requireTauriRuntime('playback volume')
  return invoke<number>('set_playback_volume', { volume })
}

export async function exportLoop(
  outputPath: string,
  format: WavFormat,
  mode: ExportMode,
): Promise<ExportResult> {
  requireTauriRuntime('exporting')
  return invoke<ExportResult>('export_loop', { outputPath, format, mode })
}

export async function loadSecondaryAudio(path: string): Promise<AudioSummary> {
  requireTauriRuntime('loading secondary audio')
  return invoke<AudioSummary>('load_secondary_audio', { path })
}

export async function clearSecondaryAudio(): Promise<void> {
  requireTauriRuntime('clearing secondary audio')
  return invoke<void>('clear_secondary_audio')
}

export async function analyzeFullTrackLoop(config?: FullLoopConfig): Promise<FullTrackLoopResult> {
  requireTauriRuntime('analyzing full-track loop')
  return invoke<FullTrackLoopResult>('analyze_full_track_loop', { config: config ?? null })
}

export async function updateFullLoopParams(params: FullLoopRenderParams): Promise<SeamPreviewData> {
  requireTauriRuntime('rendering full-track loop')
  return invoke<SeamPreviewData>('update_full_loop_params', { params })
}

export async function previewFullLoopParams(
  params: FullLoopRenderParams,
): Promise<SeamPreviewData> {
  requireTauriRuntime('previewing full-track loop')
  return invoke<SeamPreviewData>('preview_full_loop_params', { params })
}

export async function analyzeTransition(
  config?: TransitionConfig,
): Promise<TransitionAnalysisResult> {
  requireTauriRuntime('analyzing transition')
  return invoke<TransitionAnalysisResult>('analyze_transition', { config: config ?? null })
}

export async function renderTransitionMix(
  params: TransitionRenderParams,
): Promise<TransitionPreviewData> {
  requireTauriRuntime('rendering transition')
  return invoke<TransitionPreviewData>('render_transition_mix', { params })
}

export async function analyzeMashup(config?: MashupConfig): Promise<MashupAnalysisResult> {
  requireTauriRuntime('analyzing mashup')
  return invoke<MashupAnalysisResult>('analyze_mashup', { config: config ?? null })
}

export async function renderMashupMix(params: MashupRenderParams): Promise<MashupPreviewData> {
  requireTauriRuntime('rendering mashup')
  return invoke<MashupPreviewData>('render_mashup_mix', { params })
}

export async function onAnalysisProgress(
  listener: (event: AnalysisProgressEvent) => void,
): Promise<UnlistenFn> {
  requireTauriRuntime('analysis progress events')
  return listen<AnalysisProgressEvent>('analysis-progress', (event) => listener(event.payload))
}

export async function onFileDrop(handlers: {
  onEnter?: () => void
  onLeave?: () => void
  onDrop: (paths: string[]) => void
}): Promise<UnlistenFn> {
  requireTauriRuntime('file drop events')
  return getCurrentWebview().onDragDropEvent((event) => {
    const payload = event.payload
    if (payload.type === 'enter' || payload.type === 'over') handlers.onEnter?.()
    else if (payload.type === 'leave') handlers.onLeave?.()
    else if (payload.type === 'drop') {
      handlers.onLeave?.()
      handlers.onDrop(payload.paths)
    }
  })
}

export async function minimizeWindow(): Promise<void> {
  requireTauriRuntime('window controls')
  await getCurrentWindow().minimize()
}

export async function toggleMaximizeWindow(): Promise<boolean> {
  requireTauriRuntime('window controls')
  const win = getCurrentWindow()
  await win.toggleMaximize()
  return win.isMaximized()
}

export async function isWindowMaximized(): Promise<boolean> {
  requireTauriRuntime('window controls')
  return getCurrentWindow().isMaximized()
}

export async function closeWindow(): Promise<void> {
  requireTauriRuntime('window controls')
  await getCurrentWindow().close()
}
