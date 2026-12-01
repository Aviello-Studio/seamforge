import type { UnlistenFn } from '@tauri-apps/api/event'
import type {
  AnalysisConfig,
  AnalysisProgressEvent,
  AnalysisResult,
  AudioSummary,
  CrossfadeCurve,
  PlaybackMode,
  PlaybackState,
  SeamPreviewData,
  WavFormat,
} from './types'
import type {
  RenderedLoopMeta,
  UpdateLoopWorkerResult,
  WorkerRequest,
  WorkerResponse,
} from './seamforge.worker'

const WEB_ACCEPT = 'audio/*,.wav,.flac,.mp3,.ogg,.m4a,.aac,.opus,.webm'

interface ActiveAudioSnapshot {
  planar: Float32Array
  numChannels: number
  sampleRate: number
  fileName: string
  filePath: string
  formatLabel: string
  bitDepth: number | null
  trimStartSec: number
  trimEndSec: number
}

interface PendingRpc {
  resolve: (value: unknown) => void
  reject: (reason: Error) => void
}

const fileRegistry = new Map<string, File>()
let nextFileId = 1

let worker: Worker | null = null
let nextRpcId = 1
const pendingRpcs = new Map<number, PendingRpc>()
let activeAnalysisRpcId: number | null = null
const progressListeners = new Set<(event: AnalysisProgressEvent) => void>()

let pendingDecodedBuffer: AudioBuffer | null = null
let pendingSnapshot: Omit<ActiveAudioSnapshot, 'trimStartSec' | 'trimEndSec'> | null = null
let activeSnapshot: ActiveAudioSnapshot | null = null

// Web Audio API playback state (mirrors src-tauri/src/playback.rs semantics)
let audioCtx: AudioContext | null = null
let gainNode: GainNode | null = null
let activeSource: AudioBufferSourceNode | null = null
let currentVolume = 0.85

let renderedLoopBuffer: AudioBuffer | null = null
let renderedLoopMeta: RenderedLoopMeta | null = null

let playbackMode: PlaybackMode = 'idle'
let isPlaying = false
let startCtxTime = 0
let startLoopOffsetSec = 0
let pausedLoopOffsetSec = 0
let trimStartSec = 0
let trimEndSec = 0
let trimStartPosSec = 0
let pausedTrimPosSec = 0

function perceptualGain(vol: number): number {
  const clamped = Number.isFinite(vol) ? Math.min(1, Math.max(0, vol)) : 0.85
  return Math.pow(clamped, 1.6)
}

function posMod(a: number, m: number): number {
  if (m <= 0) return 0
  return ((a % m) + m) % m
}

function loopOffsetToSourceSec(meta: RenderedLoopMeta, loopOffsetSec: number): number {
  if (meta.duration <= 0) return meta.sourceStartSec
  const fadeSec = meta.fadeSamples / Math.max(1, meta.sampleRate)
  const offset = posMod(loopOffsetSec, meta.duration)
  return Math.min(meta.sourceEndSec, Math.max(meta.sourceStartSec, meta.sourceStartSec + fadeSec + offset))
}

function sourceSecToLoopOffset(meta: RenderedLoopMeta, positionSec: number): number {
  if (meta.duration <= 0) return 0
  const fadeSec = meta.fadeSamples / Math.max(1, meta.sampleRate)
  const bodyDur = Math.max(0, meta.duration - fadeSec)
  const p = Math.min(meta.sourceEndSec, Math.max(meta.sourceStartSec, positionSec))
  const bodyStartSec = meta.sourceStartSec + fadeSec
  if (p >= bodyStartSec) {
    return Math.min(meta.duration, Math.max(0, p - bodyStartSec))
  }
  return Math.min(meta.duration, Math.max(0, bodyDur + (p - meta.sourceStartSec)))
}

function computeAuditionOffset(meta: RenderedLoopMeta, leadSeconds: number): number {
  if (meta.duration <= 0) return 0
  const lead = Math.min(meta.duration * 0.45, Math.max(0.1, leadSeconds))
  return Math.max(0, meta.duration - lead)
}

function isAudioContextSupported(): boolean {
  if (typeof window === 'undefined') return false
  const win = window as Window & { webkitAudioContext?: typeof AudioContext }
  return typeof AudioContext !== 'undefined' || typeof win.webkitAudioContext !== 'undefined'
}

function ensureAudioContext(): AudioContext {
  if (!audioCtx) {
    const win = window as Window & { webkitAudioContext?: typeof AudioContext }
    const Ctor = typeof AudioContext !== 'undefined' ? AudioContext : win.webkitAudioContext
    if (!Ctor) {
      throw new Error('Web Audio API недоступен в этом браузере')
    }
    audioCtx = new Ctor()
    gainNode = audioCtx.createGain()
    gainNode.gain.value = perceptualGain(currentVolume)
    gainNode.connect(audioCtx.destination)
  }
  return audioCtx
}

function stopActiveSource(): void {
  if (!activeSource) return
  const src = activeSource
  activeSource = null
  src.onended = null
  try {
    src.stop()
  } catch {
    // Source may already be stopped
  }
  try {
    src.disconnect()
  } catch {
    // Ignore disconnect races
  }
}

function computeLivePlaybackState(): PlaybackState {
  const audioAvailable = isAudioContextSupported()
  if (playbackMode === 'loop' && renderedLoopMeta) {
    const dur = renderedLoopMeta.duration
    let offset = pausedLoopOffsetSec
    if (isPlaying && audioCtx) {
      const elapsed = Math.max(0, audioCtx.currentTime - startCtxTime)
      offset = dur > 0 ? posMod(startLoopOffsetSec + elapsed, dur) : 0
    }
    return {
      playing: isPlaying,
      mode: 'loop',
      positionSec: loopOffsetToSourceSec(renderedLoopMeta, offset),
      loopOffsetSec: offset,
      loopDurationSec: dur,
      audioAvailable,
    }
  }

  if (playbackMode === 'trim') {
    const dur = Math.max(0, trimEndSec - trimStartSec)
    let pos = pausedTrimPosSec
    if (isPlaying && audioCtx) {
      const elapsed = Math.max(0, audioCtx.currentTime - startCtxTime)
      pos = Math.min(trimEndSec, trimStartPosSec + elapsed)
      if (pos >= trimEndSec - 0.002) {
        isPlaying = false
        pausedTrimPosSec = trimEndSec
      }
    }
    return {
      playing: isPlaying,
      mode: 'trim',
      positionSec: pos,
      loopOffsetSec: Math.max(0, pos - trimStartSec),
      loopDurationSec: dur,
      audioAvailable,
    }
  }

  return {
    playing: false,
    mode: 'idle',
    positionSec: 0,
    loopOffsetSec: 0,
    loopDurationSec: renderedLoopMeta?.duration ?? 0,
    audioAvailable,
  }
}

async function startLoopFromOffset(offsetSec: number): Promise<PlaybackState> {
  if (!renderedLoopBuffer || !renderedLoopMeta || renderedLoopMeta.duration <= 0) {
    return computeLivePlaybackState()
  }
  const ctx = ensureAudioContext()
  if (ctx.state === 'suspended') {
    await ctx.resume()
  }
  stopActiveSource()

  const clampedOffset = posMod(offsetSec, renderedLoopMeta.duration)
  const source = ctx.createBufferSource()
  source.buffer = renderedLoopBuffer
  source.loop = true
  source.loopStart = 0
  source.loopEnd = renderedLoopBuffer.duration

  const env = ctx.createGain()
  const now = ctx.currentTime
  env.gain.setValueAtTime(0.0001, now)
  env.gain.linearRampToValueAtTime(1.0, now + 0.004)
  source.connect(env)
  env.connect(gainNode!)

  source.start(now, clampedOffset)
  activeSource = source
  playbackMode = 'loop'
  isPlaying = true
  startCtxTime = now
  startLoopOffsetSec = clampedOffset
  pausedLoopOffsetSec = clampedOffset
  return computeLivePlaybackState()
}

function attachWorkerHandlers(w: Worker): void {
  w.onmessage = (event: MessageEvent<WorkerResponse>) => {
    const msg = event.data
    if (msg.type === 'progress') {
      for (const listener of progressListeners) {
        listener({ progress: msg.progress, stage: msg.stage })
      }
      return
    }
    const pending = pendingRpcs.get(msg.id)
    if (!pending) return
    pendingRpcs.delete(msg.id)
    if (activeAnalysisRpcId === msg.id) {
      activeAnalysisRpcId = null
    }
    if (msg.type === 'ok') {
      pending.resolve(msg.result)
    } else {
      pending.reject(new Error(msg.error))
    }
  }

  w.onerror = (err) => {
    const error = new Error(err.message || 'Ошибка WebAssembly воркера')
    for (const [, pending] of pendingRpcs) {
      pending.reject(error)
    }
    pendingRpcs.clear()
    activeAnalysisRpcId = null
    worker = null
  }
}

function ensureWorker(): Worker {
  if (!worker) {
    worker = new Worker(new URL('./seamforge.worker.ts', import.meta.url), { type: 'module' })
    attachWorkerHandlers(worker)
  }
  return worker
}

function callWorker<T>(
  req:
    | { type: 'loadPcm'; payload: Extract<WorkerRequest, { type: 'loadPcm' }>['payload'] }
    | { type: 'applyTrim'; payload: { startSec: number; endSec: number } }
    | { type: 'cancelTrim' }
    | { type: 'clearAudio' }
    | { type: 'analyzeLoops'; payload: { config: AnalysisConfig | null } }
    | {
        type: 'updateLoopParams'
        payload: {
          startSec: number
          endSec: number
          crossfadeMs: number
          curve: CrossfadeCurve
        }
      }
    | { type: 'snapToZeroCrossing'; payload: { timeSec: number; isEnd: boolean } }
    | { type: 'exportWav'; payload: { format: WavFormat } },
  transfer: Transferable[] = [],
): Promise<T> {
  const w = ensureWorker()
  const id = nextRpcId++
  if (req.type === 'analyzeLoops') {
    activeAnalysisRpcId = id
  }
  return new Promise<T>((resolve, reject) => {
    pendingRpcs.set(id, {
      resolve: resolve as (v: unknown) => void,
      reject,
    })
    w.postMessage({ id, ...req } as WorkerRequest, transfer)
  })
}

function registerVirtualFile(file: File): string {
  const id = nextFileId++
  const safeName = file.name || `audio-${id}.wav`
  const path = `web://${id}/${safeName}`
  fileRegistry.set(path, file)
  return path
}

function inferFormatLabel(fileName: string): string {
  const dot = fileName.lastIndexOf('.')
  if (dot >= 0 && dot < fileName.length - 1) {
    return fileName.slice(dot + 1).toUpperCase()
  }
  return 'AUDIO'
}

export async function webPickAudioFile(): Promise<string | null> {
  return new Promise<string | null>((resolve) => {
    const input = document.createElement('input')
    input.type = 'file'
    input.accept = WEB_ACCEPT
    input.style.position = 'fixed'
    input.style.left = '-9999px'
    document.body.appendChild(input)

    let settled = false
    const finish = (result: string | null) => {
      if (settled) return
      settled = true
      window.removeEventListener('focus', onWindowFocus)
      input.remove()
      resolve(result)
    }

    const onWindowFocus = () => {
      window.setTimeout(() => {
        if (!settled && (!input.files || input.files.length === 0)) {
          finish(null)
        }
      }, 350)
    }

    input.addEventListener('change', () => {
      const file = input.files?.[0]
      finish(file ? registerVirtualFile(file) : null)
    })
    input.addEventListener('cancel', () => finish(null))
    window.addEventListener('focus', onWindowFocus)
    input.click()
  })
}

export async function webPickSaveWavPath(defaultName: string): Promise<string | null> {
  return defaultName
}

export async function webLoadAudio(path: string): Promise<AudioSummary> {
  const file = fileRegistry.get(path)
  if (!file) {
    throw new Error('Файл не найден в памяти браузера')
  }

  const rawBuffer = await file.arrayBuffer()
  const ctx = ensureAudioContext()
  let decoded: AudioBuffer
  try {
    decoded = await ctx.decodeAudioData(rawBuffer.slice(0))
  } catch {
    throw new Error(
      'Браузер не смог декодировать этот файл. Попробуйте WAV, MP3, FLAC, OGG, M4A или AAC (для видео и редких кодеков используйте desktop-версию SeamForge).',
    )
  }

  const numChannels = decoded.numberOfChannels
  const frames = decoded.length
  const sampleRate = decoded.sampleRate
  if (numChannels === 0 || frames === 0 || sampleRate === 0) {
    throw new Error('Аудиофайл не содержит сэмплов')
  }

  const planar = new Float32Array(numChannels * frames)
  for (let c = 0; c < numChannels; c++) {
    planar.set(decoded.getChannelData(c), c * frames)
  }

  const formatLabel = inferFormatLabel(file.name)
  const bitDepth: number | null = formatLabel === 'WAV' ? 16 : null

  pendingDecodedBuffer = decoded
  pendingSnapshot = {
    planar: new Float32Array(planar),
    numChannels,
    sampleRate,
    fileName: file.name,
    filePath: path,
    formatLabel,
    bitDepth,
  }

  return callWorker<AudioSummary>(
    {
      type: 'loadPcm',
      payload: {
        planar,
        numChannels,
        sampleRate,
        fileName: file.name,
        filePath: path,
        formatLabel,
        bitDepth,
      },
    },
    [planar.buffer],
  )
}

export async function webApplyTrim(startSec: number, endSec: number): Promise<AudioSummary> {
  stopActiveSource()
  isPlaying = false
  playbackMode = 'idle'
  renderedLoopBuffer = null
  renderedLoopMeta = null

  const summary = await callWorker<AudioSummary>({
    type: 'applyTrim',
    payload: { startSec, endSec },
  })
  if (pendingSnapshot) {
    activeSnapshot = {
      ...pendingSnapshot,
      trimStartSec: startSec,
      trimEndSec: endSec,
    }
    pendingSnapshot = null
  }
  pendingDecodedBuffer = null
  return summary
}

export async function webCancelTrim(): Promise<void> {
  stopActiveSource()
  isPlaying = false
  playbackMode = 'idle'
  pendingDecodedBuffer = null
  pendingSnapshot = null
  await callWorker<void>({ type: 'cancelTrim' })
}

export async function webClearAudio(): Promise<void> {
  stopActiveSource()
  isPlaying = false
  playbackMode = 'idle'
  pendingDecodedBuffer = null
  pendingSnapshot = null
  activeSnapshot = null
  renderedLoopBuffer = null
  renderedLoopMeta = null
  fileRegistry.clear()
  if (worker) {
    await callWorker<void>({ type: 'clearAudio' })
  }
}

export async function webAnalyzeLoops(config?: AnalysisConfig): Promise<AnalysisResult> {
  return callWorker<AnalysisResult>({
    type: 'analyzeLoops',
    payload: { config: config ?? null },
  })
}

export async function webCancelAnalysis(): Promise<void> {
  if (activeAnalysisRpcId === null || !worker) return
  const cancelledId = activeAnalysisRpcId
  activeAnalysisRpcId = null

  const oldWorker = worker
  worker = null
  oldWorker.terminate()

  const cancelledRpc = pendingRpcs.get(cancelledId)
  if (cancelledRpc) {
    pendingRpcs.delete(cancelledId)
    cancelledRpc.reject(new Error('Анализ отменён'))
  }
  for (const [id, rpc] of pendingRpcs) {
    pendingRpcs.delete(id)
    rpc.reject(new Error('Анализ отменён'))
  }

  // Restore active audio inside a fresh worker so user can immediately keep editing or re-analyze
  if (activeSnapshot) {
    const snap = activeSnapshot
    const copy = new Float32Array(snap.planar)
    await callWorker<AudioSummary>(
      {
        type: 'loadPcm',
        payload: {
          planar: copy,
          numChannels: snap.numChannels,
          sampleRate: snap.sampleRate,
          fileName: snap.fileName,
          filePath: snap.filePath,
          formatLabel: snap.formatLabel,
          bitDepth: snap.bitDepth,
        },
      },
      [copy.buffer],
    )
    await callWorker<AudioSummary>({
      type: 'applyTrim',
      payload: { startSec: snap.trimStartSec, endSec: snap.trimEndSec },
    })
  }
}

export async function webUpdateLoopParams(
  startSec: number,
  endSec: number,
  crossfadeMs: number,
  curve: CrossfadeCurve,
): Promise<SeamPreviewData> {
  const { preview, loopMeta, channels } = await callWorker<UpdateLoopWorkerResult>({
    type: 'updateLoopParams',
    payload: { startSec, endSec, crossfadeMs, curve },
  })

  const wasPlayingLoop = isPlaying && playbackMode === 'loop'
  const prevOffset = computeLivePlaybackState().loopOffsetSec

  const ctx = ensureAudioContext()
  const frameCount = Math.max(1, loopMeta.frameCount)
  const buf = ctx.createBuffer(loopMeta.numChannels, frameCount, loopMeta.sampleRate)
  for (let c = 0; c < loopMeta.numChannels; c++) {
    const ch = channels[c]
    if (ch && ch.length > 0) {
      buf.getChannelData(c).set(ch)
    }
  }
  renderedLoopBuffer = buf
  renderedLoopMeta = loopMeta

  if (wasPlayingLoop) {
    await startLoopFromOffset(prevOffset)
  }

  return preview
}

export async function webSnapToZeroCrossing(timeSec: number, isEnd: boolean): Promise<number> {
  return callWorker<number>({
    type: 'snapToZeroCrossing',
    payload: { timeSec, isEnd },
  })
}

export async function webPlayLoop(startFromSec?: number | null): Promise<PlaybackState> {
  if (!renderedLoopMeta || !renderedLoopBuffer) {
    throw new Error('Петля ещё не рассчитана')
  }
  let offset: number
  if (typeof startFromSec === 'number' && Number.isFinite(startFromSec)) {
    offset = sourceSecToLoopOffset(renderedLoopMeta, startFromSec)
  } else if (playbackMode === 'loop' && pausedLoopOffsetSec < renderedLoopMeta.duration) {
    offset = Math.max(0, pausedLoopOffsetSec)
  } else {
    offset = 0
  }
  return startLoopFromOffset(offset)
}

export async function webAuditionSeam(leadSeconds = 2.5): Promise<PlaybackState> {
  if (!renderedLoopMeta || !renderedLoopBuffer) {
    throw new Error('Петля ещё не рассчитана')
  }
  const offset = computeAuditionOffset(renderedLoopMeta, leadSeconds)
  return startLoopFromOffset(offset)
}

export async function webPlayTrimPreview(
  startSec: number,
  endSec: number,
  fromSec?: number | null,
): Promise<PlaybackState> {
  if (!pendingDecodedBuffer) {
    throw new Error('Нет файла в режиме обрезки')
  }
  const ctx = ensureAudioContext()
  if (ctx.state === 'suspended') {
    await ctx.resume()
  }
  stopActiveSource()

  const totalDur = pendingDecodedBuffer.duration
  const s = Math.min(totalDur, Math.max(0, startSec))
  const e = Math.min(totalDur, Math.max(s, endSec))
  const from =
    typeof fromSec === 'number' && Number.isFinite(fromSec) && fromSec >= s && fromSec < e
      ? fromSec
      : s
  const playDur = Math.max(0.01, e - from)

  const source = ctx.createBufferSource()
  source.buffer = pendingDecodedBuffer
  source.connect(gainNode!)

  const now = ctx.currentTime
  source.onended = () => {
    if (activeSource === source) {
      activeSource = null
      isPlaying = false
      pausedTrimPosSec = e
    }
  }
  source.start(now, from, playDur)
  activeSource = source
  playbackMode = 'trim'
  isPlaying = true
  trimStartSec = s
  trimEndSec = e
  trimStartPosSec = from
  pausedTrimPosSec = from
  startCtxTime = now

  return computeLivePlaybackState()
}

export async function webPausePlayback(): Promise<PlaybackState> {
  const live = computeLivePlaybackState()
  if (playbackMode === 'loop') {
    pausedLoopOffsetSec = live.loopOffsetSec
  } else if (playbackMode === 'trim') {
    pausedTrimPosSec = live.positionSec
  }
  stopActiveSource()
  isPlaying = false
  return computeLivePlaybackState()
}

export async function webSeekPlayback(positionSec: number): Promise<PlaybackState> {
  const clamped = Number.isFinite(positionSec) ? Math.max(0, positionSec) : 0
  if (playbackMode === 'loop' && renderedLoopMeta) {
    const offset = sourceSecToLoopOffset(renderedLoopMeta, clamped)
    pausedLoopOffsetSec = offset
    if (isPlaying) {
      return startLoopFromOffset(offset)
    }
    return computeLivePlaybackState()
  }
  if (playbackMode === 'trim') {
    const target = Math.min(trimEndSec, Math.max(trimStartSec, clamped))
    pausedTrimPosSec = target
    if (isPlaying) {
      return webPlayTrimPreview(trimStartSec, trimEndSec, target)
    }
    return computeLivePlaybackState()
  }
  return computeLivePlaybackState()
}

export async function webGetPlaybackState(): Promise<PlaybackState> {
  return computeLivePlaybackState()
}

export async function webSetPlaybackVolume(volume: number): Promise<number> {
  const clamped = Number.isFinite(volume) ? Math.min(1, Math.max(0, volume)) : 0.85
  currentVolume = clamped
  if (gainNode && audioCtx) {
    gainNode.gain.setTargetAtTime(perceptualGain(clamped), audioCtx.currentTime, 0.008)
  }
  return clamped
}

export async function webExportWav(outputName: string, format: WavFormat): Promise<string> {
  const bytes = await callWorker<Uint8Array>({
    type: 'exportWav',
    payload: { format },
  })
  const safeBytes = new Uint8Array(bytes.byteLength)
  safeBytes.set(bytes)
  const blob = new Blob([safeBytes], { type: 'audio/wav' })
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = outputName
  a.style.display = 'none'
  document.body.appendChild(a)
  a.click()
  window.setTimeout(() => {
    a.remove()
    URL.revokeObjectURL(url)
  }, 1500)
  return outputName
}

export async function webOnAnalysisProgress(
  listener: (event: AnalysisProgressEvent) => void,
): Promise<UnlistenFn> {
  progressListeners.add(listener)
  return () => {
    progressListeners.delete(listener)
  }
}

export async function webOnFileDrop(handlers: {
  onEnter?: () => void
  onLeave?: () => void
  onDrop: (paths: string[]) => void
}): Promise<UnlistenFn> {
  let dragDepth = 0

  const hasFiles = (event: DragEvent): boolean => {
    const types = event.dataTransfer?.types
    return Boolean(types && Array.from(types).includes('Files'))
  }

  const onDragEnter = (event: DragEvent) => {
    if (!hasFiles(event)) return
    event.preventDefault()
    dragDepth += 1
    if (dragDepth === 1) handlers.onEnter?.()
  }

  const onDragOver = (event: DragEvent) => {
    if (!hasFiles(event)) return
    event.preventDefault()
    if (event.dataTransfer) {
      event.dataTransfer.dropEffect = 'copy'
    }
  }

  const onDragLeave = (event: DragEvent) => {
    if (!hasFiles(event)) return
    event.preventDefault()
    dragDepth = Math.max(0, dragDepth - 1)
    if (dragDepth === 0) handlers.onLeave?.()
  }

  const onDrop = (event: DragEvent) => {
    if (!hasFiles(event)) return
    event.preventDefault()
    dragDepth = 0
    handlers.onLeave?.()
    const files = event.dataTransfer?.files
    if (!files || files.length === 0) return
    const paths: string[] = []
    for (let i = 0; i < files.length; i++) {
      const f = files.item(i)
      if (f) paths.push(registerVirtualFile(f))
    }
    if (paths.length > 0) {
      handlers.onDrop(paths)
    }
  }

  window.addEventListener('dragenter', onDragEnter)
  window.addEventListener('dragover', onDragOver)
  window.addEventListener('dragleave', onDragLeave)
  window.addEventListener('drop', onDrop)

  return () => {
    window.removeEventListener('dragenter', onDragEnter)
    window.removeEventListener('dragover', onDragOver)
    window.removeEventListener('dragleave', onDragLeave)
    window.removeEventListener('drop', onDrop)
  }
}
