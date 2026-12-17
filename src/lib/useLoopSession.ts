import { useCallback, useEffect, useLayoutEffect, useReducer, useRef, useState } from 'react'
import {
  isTauriRuntime,
  parseBackendError,
  previewFullLoopParams,
  previewSeamParams,
  snapToZeroCrossing,
  updateFullLoopParams,
  updateLoopParams,
} from '../api/backend'
import type { CrossfadeCurve, LoopCandidate } from '../api/types'
import { computeMaxCrossfadeMs, MIN_CROSSFADE_MS, MIN_LOOP_GAP_SEC } from './analysis'
import { clamp } from './format'
import { useI18n } from './i18n'
import {
  INITIAL_LOOP_SESSION_STATE,
  loopSessionReducer,
  type LoopSessionAction,
  type LoopSessionState,
  type SeamMetricAnchor,
} from './loopSessionReducer'
import { createRequestSeq } from './requestSeq'
import { type FullLoopRenderConfig, useFullLoopConfig } from './useFullLoopConfig'

export {
  INITIAL_LOOP_SESSION_STATE,
  loopSessionReducer,
  type FullLoopRenderConfig,
  type LoopSessionAction,
  type LoopSessionState,
  type SeamMetricAnchor,
}

const EMPTY_CANDIDATES: LoopCandidate[] = []
const EMPTY_BEATS: number[] = []
const SEAM_DEBOUNCE_MS = 45

export type BoundsSyncMode = 'preview' | 'commit' | 'immediate'

export interface UseLoopSessionOptions {
  onLoopCommitted?: () => void
  setStatus: (next: string | ((prev: string) => string)) => void
  flashStatus: (text: string, durationMs: number) => void
}

export function useLoopSession({
  onLoopCommitted,
  setStatus,
  flashStatus,
}: UseLoopSessionOptions) {
  const { t } = useI18n()
  const [session, dispatch] = useReducer(loopSessionReducer, INITIAL_LOOP_SESSION_STATE)
  const fullLoop = useFullLoopConfig()
  const { fullLoopConfigRef, loopScope } = fullLoop

  const [analysisSeq] = useState(createRequestSeq)
  const seamUpdateTimerRef = useRef<number | null>(null)
  const [seamSeq] = useState(createRequestSeq)
  const [snapSeq] = useState(createRequestSeq)
  // True while a preview-only (metrics-only) sync is pending, meaning the committed loop render
  // is stale and a full render must happen before playback starts.
  const seamRenderPendingRef = useRef(false)
  const audioRef = useRef(session.audio)
  const labelsRef = useRef(t)

  useLayoutEffect(() => {
    audioRef.current = session.audio
    labelsRef.current = t
  }, [session.audio, t])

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

  const markSeamRenderPending = useCallback(() => {
    clearSeamTimer()
    seamSeq.invalidate()
    seamRenderPendingRef.current = true
  }, [clearSeamTimer, seamSeq])

  const invalidateSnapSeq = useCallback(() => {
    snapSeq.invalidate()
  }, [snapSeq])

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
      seamRenderPendingRef.current = true
      const reqId = seamSeq.next()
      try {
        const fullCfg = fullLoopConfigRef.current
        const preview = fullCfg.active
          ? await updateFullLoopParams({
              strategy: fullCfg.strategy,
              startSec: nextStart,
              endSec: nextEnd,
              crossfadeMs: nextFadeMs,
              curve: nextCurve,
              tailMs: fullCfg.tailMs,
              microStretchRatio: fullCfg.microStretchRatio,
            })
          : await updateLoopParams(nextStart, nextEnd, nextFadeMs, nextCurve)
        if (seamSeq.isCurrent(reqId)) {
          seamRenderPendingRef.current = false
          onLoopCommitted?.()
          dispatch({ type: 'SEAM_PREVIEW_UPDATED', preview })
          return true
        }
        return false
      } catch (error) {
        if (seamSeq.isCurrent(reqId)) {
          setStatus(`${labelsRef.current.errorSeamRecalcPrefix}: ${parseBackendError(error).message}`)
        }
        return false
      }
    },
    [clearSeamTimer, fullLoopConfigRef, onLoopCommitted, seamSeq, setStatus],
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
        const fullCfg = fullLoopConfigRef.current
        const preview = fullCfg.active
          ? await previewFullLoopParams({
              strategy: fullCfg.strategy,
              startSec: nextStart,
              endSec: nextEnd,
              crossfadeMs: nextFadeMs,
              curve: nextCurve,
              tailMs: fullCfg.tailMs,
              microStretchRatio: fullCfg.microStretchRatio,
            })
          : await previewSeamParams(nextStart, nextEnd, nextFadeMs, nextCurve)
        if (seamSeq.isCurrent(reqId)) {
          dispatch({ type: 'SEAM_PREVIEW_UPDATED', preview })
        }
      } catch (error) {
        if (seamSeq.isCurrent(reqId)) {
          setStatus(`${labelsRef.current.errorSeamRecalcPrefix}: ${parseBackendError(error).message}`)
        }
      }
    },
    [clearSeamTimer, fullLoopConfigRef, seamSeq, setStatus],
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

  const isFullTrack = loopScope === 'fullTrack'
  const candidates = session.analysis?.candidates ?? EMPTY_CANDIDATES
  const beatTimes = session.analysis?.beatTimes ?? EMPTY_BEATS
  const duration = session.audio?.duration ?? 0
  const maxCrossfadeMs = computeMaxCrossfadeMs(session.start, session.end, isFullTrack)
  const effectiveCrossfadeMs = clamp(session.crossfadeMs, MIN_CROSSFADE_MS, maxCrossfadeMs)
  const loopDuration =
    session.seamPreview?.loopDuration ??
    Math.max(0, session.end - session.start - effectiveCrossfadeMs / 1000)
  const activeSeamMetrics = session.metricAnchor?.seamMetrics ?? null

  const updateBounds = useCallback(
    (nextStart: number, nextEnd: number, mode: BoundsSyncMode = 'preview') => {
      if (!session.audio) return
      snapSeq.invalidate()
      const s = clamp(nextStart, 0, Math.max(0, session.audio.duration - MIN_LOOP_GAP_SEC))
      const e = clamp(nextEnd, s + MIN_LOOP_GAP_SEC, session.audio.duration)
      const nextFade = clamp(
        session.crossfadeMs,
        MIN_CROSSFADE_MS,
        computeMaxCrossfadeMs(s, e, isFullTrack),
      )
      dispatch({ type: 'BOUNDS_CHANGED', start: s, end: e, crossfadeMs: nextFade })
      if (mode === 'immediate') {
        void syncSeamNow(s, e, nextFade, session.curve)
      } else {
        scheduleSeamSync(s, e, nextFade, session.curve, mode === 'commit')
      }
    },
    [
      isFullTrack,
      scheduleSeamSync,
      session.audio,
      session.crossfadeMs,
      session.curve,
      snapSeq,
      syncSeamNow,
    ],
  )

  const commitBounds = useCallback(
    (nextStart: number, nextEnd: number) => {
      updateBounds(nextStart, nextEnd, 'immediate')
    },
    [updateBounds],
  )

  const handleSnapBoundary = useCallback(
    async (which: 'start' | 'end') => {
      const capturedAudio = session.audio
      if (!capturedAudio) return
      const reqId = snapSeq.next()
      try {
        const snapped = await snapToZeroCrossing(
          which === 'start' ? session.start : session.end,
          which === 'end',
        )
        if (!snapSeq.isCurrent(reqId) || audioRef.current !== capturedAudio) return
        const nextStart =
          which === 'start' ? Math.min(snapped, session.end - MIN_LOOP_GAP_SEC) : session.start
        const nextEnd =
          which === 'end' ? Math.max(snapped, session.start + MIN_LOOP_GAP_SEC) : session.end
        commitBounds(nextStart, nextEnd)
        flashStatus(labelsRef.current.statusSnappedZeroCrossing, 2200)
      } catch (error) {
        if (snapSeq.isCurrent(reqId) && audioRef.current === capturedAudio) {
          flashStatus(`${labelsRef.current.errorSnapPrefix}: ${parseBackendError(error).message}`, 4000)
        }
      }
    },
    [commitBounds, flashStatus, session.audio, session.end, session.start, snapSeq],
  )

  const handleChangeCrossfade = useCallback(
    (ms: number) => {
      const clamped = clamp(ms, MIN_CROSSFADE_MS, maxCrossfadeMs)
      dispatch({ type: 'CROSSFADE_CHANGED', crossfadeMs: clamped })
      scheduleSeamSync(session.start, session.end, clamped, session.curve)
    },
    [maxCrossfadeMs, scheduleSeamSync, session.curve, session.end, session.start],
  )

  const handleCommitCrossfade = useCallback(
    (ms: number) => {
      const clamped = clamp(ms, MIN_CROSSFADE_MS, maxCrossfadeMs)
      void syncSeamNow(session.start, session.end, clamped, session.curve)
    },
    [maxCrossfadeMs, session.curve, session.end, session.start, syncSeamNow],
  )

  const handleChangeCurve = useCallback(
    (nextCurve: CrossfadeCurve) => {
      if (nextCurve === session.curve) return
      dispatch({ type: 'CURVE_CHANGED', curve: nextCurve })
      void syncSeamNow(session.start, session.end, effectiveCrossfadeMs, nextCurve)
    },
    [effectiveCrossfadeMs, session.curve, session.end, session.start, syncSeamNow],
  )

  return {
    session,
    dispatch,
    loopScope: fullLoop.loopScope,
    setLoopScope: fullLoop.setLoopScope,
    fullLoopStrategy: fullLoop.fullLoopStrategy,
    setFullLoopStrategy: fullLoop.setFullLoopStrategy,
    fullLoopMicroStretch: fullLoop.fullLoopMicroStretch,
    setFullLoopMicroStretch: fullLoop.setFullLoopMicroStretch,
    fullLoopTailMs: fullLoop.fullLoopTailMs,
    fullLoopMicroStretchRatio: fullLoop.fullLoopMicroStretchRatio,
    applyFullLoopAnalysis: fullLoop.applyFullLoopAnalysis,
    resetFullLoopParams: fullLoop.resetFullLoopParams,
    resetFullLoopOnClear: fullLoop.resetFullLoopOnClear,
    candidates,
    beatTimes,
    duration,
    maxCrossfadeMs,
    effectiveCrossfadeMs,
    loopDuration,
    activeSeamMetrics,
    invalidateSeamSync,
    markSeamRenderPending,
    invalidateSnapSeq,
    nextAnalysisRunId,
    isCurrentAnalysisRun,
    syncSeamNow,
    scheduleSeamSync,
    isSeamRenderPending,
    updateBounds,
    commitBounds,
    handleSnapBoundary,
    handleChangeCrossfade,
    handleCommitCrossfade,
    handleChangeCurve,
  }
}
