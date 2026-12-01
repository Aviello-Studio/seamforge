import initWasm, { SeamForgeEngine } from '../wasm-pkg/seamforge_wasm.js'
import type {
  AnalysisConfig,
  AnalysisResult,
  AudioSummary,
  CrossfadeCurve,
  SeamPreviewData,
  WavFormat,
} from './types'

export interface RenderedLoopMeta {
  sampleRate: number
  numChannels: number
  frameCount: number
  duration: number
  sourceStartSec: number
  sourceEndSec: number
  fadeSamples: number
}

export interface UpdateLoopWorkerResult {
  preview: SeamPreviewData
  loopMeta: RenderedLoopMeta
  channels: Float32Array[]
}

export type WorkerRequest =
  | {
      id: number
      type: 'loadPcm'
      payload: {
        planar: Float32Array
        numChannels: number
        sampleRate: number
        fileName: string
        filePath: string
        formatLabel: string
        bitDepth: number | null
      }
    }
  | {
      id: number
      type: 'applyTrim'
      payload: { startSec: number; endSec: number }
    }
  | { id: number; type: 'cancelTrim' }
  | { id: number; type: 'clearAudio' }
  | {
      id: number
      type: 'analyzeLoops'
      payload: { config: AnalysisConfig | null }
    }
  | {
      id: number
      type: 'updateLoopParams'
      payload: {
        startSec: number
        endSec: number
        crossfadeMs: number
        curve: CrossfadeCurve
      }
    }
  | {
      id: number
      type: 'snapToZeroCrossing'
      payload: { timeSec: number; isEnd: boolean }
    }
  | {
      id: number
      type: 'exportWav'
      payload: { format: WavFormat }
    }

export type WorkerResponse =
  | { type: 'progress'; progress: number; stage: string }
  | { id: number; type: 'ok'; result: unknown }
  | { id: number; type: 'error'; error: string }

interface WorkerScope {
  onmessage: ((event: MessageEvent<WorkerRequest>) => void) | null
  postMessage(message: WorkerResponse, transfer?: Transferable[]): void
}

const workerScope = self as unknown as WorkerScope

let enginePromise: Promise<SeamForgeEngine> | null = null

async function getEngine(): Promise<SeamForgeEngine> {
  if (!enginePromise) {
    enginePromise = initWasm().then(() => new SeamForgeEngine())
  }
  return enginePromise
}

workerScope.onmessage = async (event: MessageEvent<WorkerRequest>) => {
  const req = event.data
  try {
    const engine = await getEngine()
    switch (req.type) {
      case 'loadPcm': {
        const p = req.payload
        const json = engine.load_pcm(
          p.planar,
          p.numChannels,
          p.sampleRate,
          p.fileName,
          p.filePath,
          p.formatLabel,
          p.bitDepth ?? undefined,
        )
        const summary = JSON.parse(json) as AudioSummary
        workerScope.postMessage({ id: req.id, type: 'ok', result: summary })
        return
      }
      case 'applyTrim': {
        const json = engine.apply_trim(req.payload.startSec, req.payload.endSec)
        const summary = JSON.parse(json) as AudioSummary
        workerScope.postMessage({ id: req.id, type: 'ok', result: summary })
        return
      }
      case 'cancelTrim': {
        engine.cancel_trim()
        workerScope.postMessage({ id: req.id, type: 'ok', result: undefined })
        return
      }
      case 'clearAudio': {
        engine.clear_audio()
        workerScope.postMessage({ id: req.id, type: 'ok', result: undefined })
        return
      }
      case 'analyzeLoops': {
        const cfgJson = req.payload.config ? JSON.stringify(req.payload.config) : undefined
        const json = engine.analyze_loops(cfgJson, (progress: number, stage: string) => {
          workerScope.postMessage({ type: 'progress', progress, stage })
        })
        const result = JSON.parse(json) as AnalysisResult
        workerScope.postMessage({ id: req.id, type: 'ok', result })
        return
      }
      case 'updateLoopParams': {
        const p = req.payload
        const previewJson = engine.update_loop_params(
          p.startSec,
          p.endSec,
          p.crossfadeMs,
          p.curve,
        )
        const preview = JSON.parse(previewJson) as SeamPreviewData
        const loopMeta = JSON.parse(engine.get_rendered_loop_meta()) as RenderedLoopMeta
        const channels: Float32Array[] = []
        const transferables: Transferable[] = []
        for (let c = 0; c < loopMeta.numChannels; c++) {
          const ch = engine.get_rendered_loop_channel(c)
          channels.push(ch)
          transferables.push(ch.buffer)
        }
        const payload: UpdateLoopWorkerResult = { preview, loopMeta, channels }
        workerScope.postMessage({ id: req.id, type: 'ok', result: payload }, transferables)
        return
      }
      case 'snapToZeroCrossing': {
        const snapped = engine.snap_to_zero_crossing(req.payload.timeSec, req.payload.isEnd)
        workerScope.postMessage({ id: req.id, type: 'ok', result: snapped })
        return
      }
      case 'exportWav': {
        const bytes = engine.export_wav_bytes(req.payload.format)
        workerScope.postMessage({ id: req.id, type: 'ok', result: bytes }, [bytes.buffer])
        return
      }
    }
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err)
    workerScope.postMessage({ id: req.id, type: 'error', error: message })
  }
}
