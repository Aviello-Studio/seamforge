import { useCallback, useEffect, useEffectEvent, useReducer, useRef, useState } from 'react'
import {
  isTauriRuntime,
  parseBackendError,
  previewSeamParams,
  updateLoopParams,
} from '../api/backend'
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
  MIN_CROSSFADE_MS,
  MIN_LOOP_GAP_SEC,
} from './analysis'
import { clamp } from './format'
import { createRequestSeq } from './requestSeq'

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
  | { type: 'FILE_LOAD_FAILED'; error: string }
  | { type: 'LOAD_ERROR_SET'; error: string | null }
  | { type: 'TRIM_CANCELLED' }
  | { type: 'TRIM_APPLIED'; audio: AudioSummary }
  | { type: 'PROJECT_CLEARED' }
  | { type: 'ANALYSIS_MODE_CHANGED'; mode: AnalysisMode }
  | { type: 'ANALYSIS_STARTED'; mode: AnalysisMode }
  | { type: 'ANALYSIS_PROGRESS'; progress: number; stage: AnalysisStageKey }
  | { type: 'ANALYSIS_SUCCEEDED'; result: AnalysisResult }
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
      return {
        ...state,
        pendingAudio: null,
        audio: action.audio,
        loadError: null,
        start: 0,
        end: action.audio.duration,
        crossfadeMs: DEFAULT_CROSSFADE_MS,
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

const EMPTY_CANDIDATES: LoopCandidate[] = []
const EMPTY_BEATS: number[] = []
const SEAM_DEBOUNCE_MS = 45

export type BoundsSyncMode = 'preview' | 'commit' | 'immediate'

export function useLoopSession(onSeamError: (message: string) => void) {
  const [session, dispatch] = useReducer(loopSessionReducer, INITIAL_LOOP_SESSION_STATE)
  const [analysisSeq] = useState(createRequestSeq)
  const seamUpdateTimerRef = useRef<number | null>(null)
  const [seamSeq] = useState(createRequestSeq)
  // True while a preview-only (metrics-only) sync is pending, meaning the committed loop render
  // is stale and a full render must happen before playback starts.
  const seamRenderPendingRef = useRef(false)
  const emitSeamError = useEffectEvent(onSeamError)

  const clearSeamTimer = useCallback(() => {
    if (seamUpdateTimerRef.current !== null) {
      window.clearTimeout(seamUpdateTimerRef.current)
      seamUpdateTimerRef.current = null
    }
  }, [])

  const invalidateSeamSync = useCallback(() => {
    seamSeq.invalidate()
    seamRenderPendingRef.current = false
    clearSeamTimer()
  }, [clearSeamTimer, seamSeq])

  const nextAnalysisRunId = useCallback(() => analysisSeq.next(), [analysisSeq])

  const isCurrentAnalysisRun = useCallback(
    (runId: number) => analysisSeq.isCurrent(runId),
    [analysisSeq],
  )

  // Full render + playback-buffer commit. Clears the stale-render flag on success.
  // Returns true when this request committed cleanly (or outside Tauri), false if failed/superseded.
  const syncSeamNow = useCallback(
    async (
      nextStart: number,
      nextEnd: number,
      nextFadeMs: number,
      nextCurve: CrossfadeCurve,
    ): Promise<boolean> => {
      clearSeamTimer()
      if (!isTauriRuntime()) return true
      const reqId = seamSeq.next()
      try {
        const preview = await updateLoopParams(nextStart, nextEnd, nextFadeMs, nextCurve)
        if (seamSeq.isCurrent(reqId)) {
          seamRenderPendingRef.current = false
          dispatch({ type: 'SEAM_PREVIEW_UPDATED', preview })
          return true
        }
        return false
      } catch (error) {
        if (seamSeq.isCurrent(reqId)) {
          emitSeamError(parseBackendError(error).message)
        }
        return false
      }
    },
    [clearSeamTimer, seamSeq],
  )

  // Metrics-only sync for debounced boundary drags: avoids the full loop-render cost per tick.
  // Leaves the committed render stale until a full sync runs (before playback, export, or on drag end).
  const syncPreviewOnly = useCallback(
    async (
      nextStart: number,
      nextEnd: number,
      nextFadeMs: number,
      nextCurve: CrossfadeCurve,
    ) => {
      clearSeamTimer()
      if (!isTauriRuntime()) return
      seamRenderPendingRef.current = true
      const reqId = seamSeq.next()
      try {
        const preview = await previewSeamParams(nextStart, nextEnd, nextFadeMs, nextCurve)
        if (seamSeq.isCurrent(reqId)) {
          dispatch({ type: 'SEAM_PREVIEW_UPDATED', preview })
        }
      } catch (error) {
        if (seamSeq.isCurrent(reqId)) {
          emitSeamError(parseBackendError(error).message)
        }
      }
    },
    [clearSeamTimer, seamSeq],
  )

  const scheduleSeamSync = useCallback(
    (
      nextStart: number,
      nextEnd: number,
      nextFadeMs: number,
      nextCurve: CrossfadeCurve,
      commitFull = false,
    ) => {
      clearSeamTimer()
      // Mark render stale immediately (not after the debounce fires) so Play/Audition/Export
      // pressed within the 45 ms debounce window still flush the updated loop parameters.
      seamRenderPendingRef.current = true
      seamUpdateTimerRef.current = window.setTimeout(() => {
        seamUpdateTimerRef.current = null
        if (commitFull) {
          void syncSeamNow(nextStart, nextEnd, nextFadeMs, nextCurve)
        } else {
          void syncPreviewOnly(nextStart, nextEnd, nextFadeMs, nextCurve)
        }
      }, SEAM_DEBOUNCE_MS)
    },
    [clearSeamTimer, syncPreviewOnly, syncSeamNow],
  )

  const isSeamRenderPending = useCallback(() => seamRenderPendingRef.current, [])

  useEffect(() => {
    return () => {
      clearSeamTimer()
    }
  }, [clearSeamTimer])

  const candidates = session.analysis?.candidates ?? EMPTY_CANDIDATES
  const beatTimes = session.analysis?.beatTimes ?? EMPTY_BEATS
  const duration = session.audio?.duration ?? 0
  const maxCrossfadeMs = computeMaxCrossfadeMs(session.start, session.end)
  const effectiveCrossfadeMs = clamp(session.crossfadeMs, MIN_CROSSFADE_MS, maxCrossfadeMs)
  const loopDuration =
    session.seamPreview?.loopDuration ??
    Math.max(0, session.end - session.start - effectiveCrossfadeMs / 1000)
  const activeSeamMetrics = session.metricAnchor?.seamMetrics ?? null

  const updateBounds = useCallback(
    (nextStart: number, nextEnd: number, mode: BoundsSyncMode = 'preview') => {
      if (!session.audio) return
      const s = clamp(nextStart, 0, Math.max(0, session.audio.duration - MIN_LOOP_GAP_SEC))
      const e = clamp(nextEnd, s + MIN_LOOP_GAP_SEC, session.audio.duration)
      const nextFade = clamp(session.crossfadeMs, MIN_CROSSFADE_MS, computeMaxCrossfadeMs(s, e))
      dispatch({ type: 'BOUNDS_CHANGED', start: s, end: e, crossfadeMs: nextFade })
      if (mode === 'immediate') {
        void syncSeamNow(s, e, nextFade, session.curve)
      } else {
        scheduleSeamSync(s, e, nextFade, session.curve, mode === 'commit')
      }
    },
    [scheduleSeamSync, session.audio, session.crossfadeMs, session.curve, syncSeamNow],
  )

  const commitBounds = useCallback(
    (nextStart: number, nextEnd: number) => {
      updateBounds(nextStart, nextEnd, 'immediate')
    },
    [updateBounds],
  )

  return {
    session,
    dispatch,
    candidates,
    beatTimes,
    duration,
    maxCrossfadeMs,
    effectiveCrossfadeMs,
    loopDuration,
    activeSeamMetrics,
    invalidateSeamSync,
    nextAnalysisRunId,
    isCurrentAnalysisRun,
    syncSeamNow,
    scheduleSeamSync,
    isSeamRenderPending,
    updateBounds,
    commitBounds,
  }
}
