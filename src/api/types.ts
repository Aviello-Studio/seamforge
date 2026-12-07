export type CrossfadeCurve = 'constantGain' | 'equalPower'

export type AnalysisRegime = 'metered' | 'elasticRubato' | 'beatlessContinuous'

export type AnalysisStageKey =
  | 'preparing'
  | 'features'
  | 'hpss'
  | 'chromaVocal'
  | 'tempo'
  | 'candidates'
  | 'seamAlign'
  | 'ranking'
  | 'rendering'
  | 'done'

export type BackendErrorKind =
  | 'io'
  | 'decode'
  | 'dsp'
  | 'noAudioLoaded'
  | 'noLoopRendered'
  | 'invalidParams'
  | 'audioDevice'
  | 'cancelled'
  | 'internal'

export interface BackendError {
  kind: BackendErrorKind
  message: string
}

export type AnalysisMode = 'auto' | 'rhythmic' | 'vocal' | 'ambient'

export interface AnalysisConfig {
  mode: AnalysisMode
  maxCrossfadeMs?: number | null
  minLoopSec?: number | null
}

export type WavFormat = 'pcm16' | 'pcm24' | 'float32'

export type ExportMode = 'loopOnly' | 'taggedWav' | 'splitIntroLoop'

export interface ExportResult {
  files: string[]
  loopStartSample: number
  loopLengthSamples: number
  sampleRate: number
}

export interface AudioSummary {
  fileName: string
  filePath: string
  sampleRate: number
  channels: number
  duration: number
  bitDepth: number | null
  formatLabel: string
  peaks: [number, number][]
}

export interface CandidateDiagnostics {
  harmony: number
  recurrence: number
  rhythm: number
  phase: number
  timbre: number
}

export interface SeamMetrics {
  subBassCorr: number
  energyJumpDb: number
  spectralDist: number
  vocalCutRisk: number
  beatJitterMs: number
  barPhaseErr: number
}

export interface LoopCandidate {
  id: number
  start: number
  end: number
  loopDuration: number
  confidence: number
  crossfadeMs: number
  curve: CrossfadeCurve
  bars: number | null
  diagnostics: CandidateDiagnostics
  seamMetrics: SeamMetrics
  barPhase: number
}

export interface AnalysisResult {
  bpm: number
  beatsPerBar: number
  beatTimes: number[]
  candidates: LoopCandidate[]
  downbeatOffset: number
  regime: AnalysisRegime
  meterConfidence: number
  bpmConfidence: number
  durationSec: number
  sampleRate: number
}

export interface AnalysisProgressEvent {
  progress: number
  stage: string
}

export interface SeamPreviewData {
  tail: number[]
  head: number[]
  blended: number[]
  crossfadeStartRatio: number
  crossfadeEndRatio: number
  phaseCorrelation: number
  seamContinuity: number
  loopDuration: number
}

export type PlaybackMode = 'idle' | 'loop' | 'trim'

export interface PlaybackState {
  playing: boolean
  mode: PlaybackMode
  positionSec: number
  loopOffsetSec: number
  loopDurationSec: number
  audioAvailable: boolean
  audioError?: string | null
}
