import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { open, save } from '@tauri-apps/plugin-dialog'
import type {
  AnalysisConfig,
  AnalysisProgressEvent,
  AnalysisResult,
  AudioSummary,
  CrossfadeCurve,
  PlaybackState,
  SeamPreviewData,
  WavFormat,
} from './types'

export const AUDIO_EXTENSIONS = ['wav', 'flac', 'mp3', 'ogg', 'm4a', 'aac', 'aiff', 'aif', 'opus', 'wma']
export const VIDEO_EXTENSIONS = ['mp4', 'mov', 'mkv', 'webm', 'avi', 'wmv', 'm4v', '3gp', 'mpeg', 'mpg']
export const MEDIA_EXTENSIONS = [...AUDIO_EXTENSIONS, ...VIDEO_EXTENSIONS]

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

export function isWebRuntime(): boolean {
  return typeof window !== 'undefined' && !isTauriRuntime() && typeof Worker !== 'undefined'
}

let webBackendPromise: Promise<typeof import('./webBackend')> | null = null
function loadWebBackend(): Promise<typeof import('./webBackend')> {
  if (!webBackendPromise) {
    webBackendPromise = import('./webBackend')
  }
  return webBackendPromise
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
  if (!isTauriRuntime()) {
    if (!isWebRuntime()) return null
    return (await loadWebBackend()).webPickAudioFile()
  }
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
  if (!isTauriRuntime()) {
    if (!isWebRuntime()) return null
    return (await loadWebBackend()).webPickSaveWavPath(defaultName)
  }
  return save({
    title: labels?.title ?? 'Export seamless WAV loop',
    defaultPath: defaultName,
    filters: [{ name: labels?.wavFilter ?? 'WAV Audio', extensions: ['wav'] }],
  })
}

export async function loadAudio(path: string): Promise<AudioSummary> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webLoadAudio(path)
  }
  return invoke<AudioSummary>('load_audio', { path })
}

export async function applyTrim(startSec: number, endSec: number): Promise<AudioSummary> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webApplyTrim(startSec, endSec)
  }
  return invoke<AudioSummary>('apply_trim', { startSec, endSec })
}

export async function cancelTrim(): Promise<void> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webCancelTrim()
  }
  return invoke<void>('cancel_trim')
}

export async function clearAudio(): Promise<void> {
  if (!isTauriRuntime()) {
    if (!isWebRuntime()) return
    return (await loadWebBackend()).webClearAudio()
  }
  return invoke<void>('clear_audio')
}

export async function analyzeLoops(config?: AnalysisConfig): Promise<AnalysisResult> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webAnalyzeLoops(config)
  }
  return invoke<AnalysisResult>('analyze_loops', { config: config ?? null })
}

export async function cancelAnalysis(): Promise<void> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webCancelAnalysis()
  }
  return invoke<void>('cancel_analysis')
}

export async function updateLoopParams(
  startSec: number,
  endSec: number,
  crossfadeMs: number,
  curve: CrossfadeCurve,
): Promise<SeamPreviewData> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webUpdateLoopParams(startSec, endSec, crossfadeMs, curve)
  }
  return invoke<SeamPreviewData>('update_loop_params', {
    startSec,
    endSec,
    crossfadeMs,
    curve,
  })
}

export async function snapToZeroCrossing(timeSec: number, isEnd: boolean): Promise<number> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webSnapToZeroCrossing(timeSec, isEnd)
  }
  return invoke<number>('snap_to_zero_crossing', { timeSec, isEnd })
}

export async function playLoop(startFromSec?: number | null): Promise<PlaybackState> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webPlayLoop(startFromSec)
  }
  return invoke<PlaybackState>('play_loop', { startFromSec: startFromSec ?? null })
}

export async function auditionSeam(leadSeconds = 2.5): Promise<PlaybackState> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webAuditionSeam(leadSeconds)
  }
  return invoke<PlaybackState>('audition_seam', { leadSeconds })
}

export async function playTrimPreview(
  startSec: number,
  endSec: number,
  fromSec?: number | null,
): Promise<PlaybackState> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webPlayTrimPreview(startSec, endSec, fromSec)
  }
  return invoke<PlaybackState>('play_trim_preview', {
    startSec,
    endSec,
    fromSec: fromSec ?? null,
  })
}

export async function pausePlayback(): Promise<PlaybackState> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webPausePlayback()
  }
  return invoke<PlaybackState>('pause_playback')
}

export async function seekPlayback(positionSec: number): Promise<PlaybackState> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webSeekPlayback(positionSec)
  }
  return invoke<PlaybackState>('seek_playback', { positionSec })
}

export async function getPlaybackState(): Promise<PlaybackState> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webGetPlaybackState()
  }
  return invoke<PlaybackState>('get_playback_state')
}

export async function setPlaybackVolume(volume: number): Promise<number> {
  if (!isTauriRuntime()) {
    if (!isWebRuntime()) return volume
    return (await loadWebBackend()).webSetPlaybackVolume(volume)
  }
  return invoke<number>('set_playback_volume', { volume })
}

export async function exportWav(outputPath: string, format: WavFormat): Promise<string> {
  if (!isTauriRuntime() && isWebRuntime()) {
    return (await loadWebBackend()).webExportWav(outputPath, format)
  }
  return invoke<string>('export_wav', { outputPath, format })
}

export async function onAnalysisProgress(
  listener: (event: AnalysisProgressEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    if (!isWebRuntime()) return () => undefined
    return (await loadWebBackend()).webOnAnalysisProgress(listener)
  }
  return listen<AnalysisProgressEvent>('analysis-progress', (event) => listener(event.payload))
}

export async function onFileDrop(handlers: {
  onEnter?: () => void
  onLeave?: () => void
  onDrop: (paths: string[]) => void
}): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    if (!isWebRuntime()) return () => undefined
    return (await loadWebBackend()).webOnFileDrop(handlers)
  }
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
  if (!isTauriRuntime()) return
  await getCurrentWindow().minimize()
}

export async function toggleMaximizeWindow(): Promise<boolean> {
  if (!isTauriRuntime()) return false
  const win = getCurrentWindow()
  await win.toggleMaximize()
  return win.isMaximized()
}

export async function isWindowMaximized(): Promise<boolean> {
  if (!isTauriRuntime()) return false
  return getCurrentWindow().isMaximized()
}

export async function closeWindow(): Promise<void> {
  if (!isTauriRuntime()) return
  await getCurrentWindow().close()
}
