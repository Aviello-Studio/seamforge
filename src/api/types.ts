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
  | 'noAudioLoaded'
  | 'noLoopRendered'
  | 'invalidParams'
  | 'audioDevice'
  | 'cancelled'
  | 'internal'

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
  stage: AnalysisStageKey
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

export type KeyMode = 'major' | 'minor'

export interface MusicalKey {
  tonic: number
  mode: KeyMode
  label: string
  camelot: string
  confidence: number
}

export type LoopScope = 'section' | 'fullTrack'

export type FullLoopStrategy = 'edgeWrap' | 'tailFoldback'

export interface FullLoopConfig {
  strategy: FullLoopStrategy
  mode: AnalysisMode
  tailMs: number
  enableMicroStretch: boolean
}

export interface FullLoopRenderParams {
  strategy: FullLoopStrategy
  startSec: number
  endSec: number
  crossfadeMs: number
  curve: CrossfadeCurve
  tailMs: number
  microStretchRatio: number
}

export interface FullTrackLoopResult {
  bpm: number | null
  beatsPerBar: number | null
  beatTimes: number[]
  downbeatOffset: number
  regime: AnalysisRegime
  key: MusicalKey
  durationSec: number
  sampleRate: number
  activeStartSec: number
  activeEndSec: number
  candidates: LoopCandidate[]
  recommendedMicroStretch: number
  recommendedTailMs: number
}

export type TransitionStyle = 'eqBassSwap' | 'smoothCrossfade' | 'filterSweep' | 'echoOut'

export interface TransitionConfig {
  style: TransitionStyle
  overlapBars: number
  enableKeyMatch: boolean
  enableTempoRamp: boolean
  maxTempoStretchPct: number
}

export interface TransitionCandidate {
  id: number
  exitASec: number
  entryBSec: number
  overlapSec: number
  overlapBars: number
  style: TransitionStyle
  targetBpm: number | null
  speedRatioB: number
  pitchShiftB: number
  confidence: number
  harmonicCompatibility: number
  camelotDistance: number
  vocalClashRisk: number
  tempoMatchScore: number
}

export interface TransitionAnalysisResult {
  bpmA: number | null
  bpmB: number | null
  keyA: MusicalKey
  keyB: MusicalKey
  camelotDistance: number
  recommendedPitchShiftB: number
  durationASec: number
  durationBSec: number
  beatTimesA: number[]
  beatTimesB: number[]
  candidates: TransitionCandidate[]
}

export interface TransitionRenderParams {
  exitASec: number
  entryBSec: number
  overlapSec: number
  style: TransitionStyle
  enableTempoRamp: boolean
  pitchShiftB: number
  targetBpm: number | null
  bpmA: number | null
  bpmB: number | null
}

export interface TransitionPreviewData {
  curveALow: number[]
  curveBLow: number[]
  curveAMidHigh: number[]
  curveBMidHigh: number[]
  transitionStartSec: number
  transitionEndSec: number
  totalDurationSec: number
  loudnessGainBDb: number
}

export type MashupRole = 'aBeatBVocal' | 'bBeatAVocal' | 'harmonicBlend' | 'custom'

export type BassSource = 'auto' | 'trackA' | 'trackB' | 'both'

export interface MashupConfig {
  role: MashupRole
  maxPitchShift: number
  allowTempoMatch: boolean
}

export interface MashupCandidate {
  id: number
  role: MashupRole
  targetBpm: number
  speedRatioA: number
  speedRatioB: number
  pitchShiftA: number
  pitchShiftB: number
  offsetBSec: number
  offsetBarsB: number
  mashability: number
  harmonicScore: number
  rhythmScore: number
  spectralBalance: number
  vocalClashRisk: number
}

export interface MashupAnalysisResult {
  bpmA: number | null
  bpmB: number | null
  keyA: MusicalKey
  keyB: MusicalKey
  camelotDistance: number
  durationASec: number
  durationBSec: number
  candidates: MashupCandidate[]
}

export interface MashupRenderParams {
  role: MashupRole
  targetBpm: number
  bpmA: number | null
  bpmB: number | null
  pitchShiftA: number
  pitchShiftB: number
  offsetBSec: number
  balance: number
  separationStrength: number
  duckingDb: number
  bassSource: BassSource
}

export interface MashupPreviewData {
  energyA: number[]
  energyB: number[]
  duckingCurve: number[]
  totalDurationSec: number
  effectiveBpm: number
  loudnessGainADb: number
  loudnessGainBDb: number
}
