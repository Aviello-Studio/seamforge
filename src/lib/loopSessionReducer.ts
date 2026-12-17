import type {
  AnalysisMode,
  AnalysisResult,
  AnalysisStageKey,
  AudioSummary,
  CrossfadeCurve,
  LoopCandidate,
  SeamMetrics,
  SeamPreviewData,
} from '../api/types'
import {
  computeMaxCrossfadeMs,
  DEFAULT_CROSSFADE_MS,
  isWithinVocalRiskTolerance,
} from './analysis'

export interface SeamMetricAnchor {
  start: number
  end: number
  seamMetrics: SeamMetrics
}

export interface LoopSessionState {
  audio: AudioSummary | null
  pendingAudio: AudioSummary | null
  isLoadingFile: boolean
  loadError: string | null
  start: number
  end: number
  crossfadeMs: number
  curve: CrossfadeCurve
  seamPreview: SeamPreviewData | null
  analyzing: boolean
  analysisMode: AnalysisMode
  progress: number
  progressStage: AnalysisStageKey | ''
  analysis: AnalysisResult | null
  selectedCandidateId: number | null
  metricAnchor: SeamMetricAnchor | null
}

export const INITIAL_LOOP_SESSION_STATE: LoopSessionState = {
  audio: null,
  pendingAudio: null,
  isLoadingFile: false,
  loadError: null,
  start: 0,
  end: 0,
  crossfadeMs: DEFAULT_CROSSFADE_MS,
  curve: 'equalPower',
  seamPreview: null,
  analyzing: false,
  analysisMode: 'auto',
  progress: 0,
  progressStage: '',
  analysis: null,
  selectedCandidateId: null,
  metricAnchor: null,
}

export type LoopSessionAction =
  | { type: 'FILE_LOAD_STARTED' }
  | { type: 'FILE_LOAD_SUCCEEDED'; summary: AudioSummary }
  | { type: 'FILE_LOAD_CANCELLED' }
  | { type: 'FILE_LOAD_FAILED'; error: string }
  | { type: 'LOAD_ERROR_SET'; error: string | null }
  | { type: 'TRIM_CANCELLED' }
  | { type: 'TRIM_APPLIED'; audio: AudioSummary }
  | { type: 'PRIMARY_TRACK_SWAPPED'; audio: AudioSummary }
  | { type: 'PROJECT_CLEARED' }
  | { type: 'ANALYSIS_MODE_CHANGED'; mode: AnalysisMode }
  | { type: 'ANALYSIS_STARTED'; mode: AnalysisMode }
  | { type: 'ANALYSIS_PROGRESS'; progress: number; stage: AnalysisStageKey }
  | { type: 'ANALYSIS_SUCCEEDED'; result: AnalysisResult }
  | { type: 'ANALYSIS_CLEARED' }
  | { type: 'ANALYSIS_STOPPED' }
  | { type: 'CANDIDATE_APPLIED'; candidate: LoopCandidate }
  | { type: 'BOUNDS_CHANGED'; start: number; end: number; crossfadeMs: number }
  | { type: 'CROSSFADE_CHANGED'; crossfadeMs: number }
  | { type: 'CURVE_CHANGED'; curve: CrossfadeCurve }
  | { type: 'SEAM_PREVIEW_UPDATED'; preview: SeamPreviewData | null }

export function loopSessionReducer(
  state: LoopSessionState,
  action: LoopSessionAction,
): LoopSessionState {
  switch (action.type) {
    case 'FILE_LOAD_STARTED':
      return {
        ...state,
        isLoadingFile: true,
        loadError: null,
        analyzing: false,
        progress: 0,
        progressStage: '',
      }
    case 'FILE_LOAD_SUCCEEDED':
      return {
        ...state,
        isLoadingFile: false,
        loadError: null,
        pendingAudio: action.summary,
      }
    case 'FILE_LOAD_CANCELLED':
      return {
        ...state,
        isLoadingFile: false,
      }
    case 'FILE_LOAD_FAILED':
      return {
        ...state,
        isLoadingFile: false,
        loadError: action.error,
      }
    case 'LOAD_ERROR_SET':
      return {
        ...state,
        loadError: action.error,
      }
    case 'TRIM_CANCELLED':
      return {
        ...state,
        pendingAudio: null,
      }
    case 'TRIM_APPLIED':
    case 'PRIMARY_TRACK_SWAPPED':
      return {
        ...state,
        pendingAudio: null,
        audio: action.audio,
        loadError: null,
        start: 0,
        end: action.audio.duration,
        crossfadeMs: Math.min(
          DEFAULT_CROSSFADE_MS,
          computeMaxCrossfadeMs(0, action.audio.duration),
        ),
        curve: 'equalPower',
        seamPreview: null,
        analyzing: false,
        progress: 0,
        progressStage: '',
        analysis: null,
        selectedCandidateId: null,
        metricAnchor: null,
      }
    case 'PROJECT_CLEARED':
      return {
        ...INITIAL_LOOP_SESSION_STATE,
        analysisMode: state.analysisMode,
      }
    case 'ANALYSIS_MODE_CHANGED':
      return {
        ...state,
        analysisMode: action.mode,
      }
    case 'ANALYSIS_STARTED':
      return {
        ...state,
        analysisMode: action.mode,
        analyzing: true,
        progress: 0.02,
        progressStage: 'preparing',
      }
    case 'ANALYSIS_PROGRESS':
      if (!state.analyzing) return state
      return {
        ...state,
        progress: action.progress,
        progressStage: action.stage,
      }
    case 'ANALYSIS_SUCCEEDED':
      return {
        ...state,
        analysis: action.result,
        ...(action.result.candidates.length === 0
          ? { selectedCandidateId: null, metricAnchor: null }
          : null),
      }
    case 'ANALYSIS_CLEARED':
      return {
        ...state,
        analysis: null,
        selectedCandidateId: null,
        metricAnchor: null,
      }
    case 'ANALYSIS_STOPPED':
      return {
        ...state,
        analyzing: false,
        progress: 0,
        progressStage: '',
      }
    case 'CANDIDATE_APPLIED':
      return {
        ...state,
        selectedCandidateId: action.candidate.id,
        start: action.candidate.start,
        end: action.candidate.end,
        crossfadeMs: action.candidate.crossfadeMs,
        curve: action.candidate.curve,
        metricAnchor: {
          start: action.candidate.start,
          end: action.candidate.end,
          seamMetrics: action.candidate.seamMetrics,
        },
      }
    case 'BOUNDS_CHANGED': {
      const keepMetrics =
        state.metricAnchor !== null &&
        isWithinVocalRiskTolerance(
          action.start,
          action.end,
          state.metricAnchor.start,
          state.metricAnchor.end,
        )
      return {
        ...state,
        start: action.start,
        end: action.end,
        crossfadeMs: action.crossfadeMs,
        selectedCandidateId: null,
        metricAnchor: keepMetrics ? state.metricAnchor : null,
      }
    }
    case 'CROSSFADE_CHANGED':
      return {
        ...state,
        crossfadeMs: action.crossfadeMs,
        selectedCandidateId: null,
      }
    case 'CURVE_CHANGED':
      return {
        ...state,
        curve: action.curve,
        selectedCandidateId: null,
      }
    case 'SEAM_PREVIEW_UPDATED':
      return {
        ...state,
        seamPreview: action.preview,
      }
  }
}
