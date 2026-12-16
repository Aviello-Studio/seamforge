import type React from 'react'
import { useCallback, useEffect } from 'react'
import {
  analyzeLoops,
  cancelAnalysis,
  onAnalysisProgress,
  parseBackendError,
} from '../api/backend'
import type { AnalysisMode, AudioSummary, CrossfadeCurve, LoopCandidate } from '../api/types'
import { useI18n } from './i18n'
import type { LoopSessionAction } from './loopSessionReducer'
import type { PlayheadStore } from './playheadStore'
import { defaultAuditionPoint } from './usePlaybackTransport'

export interface UseAnalysisControllerParams {
  audio: AudioSummary | null
  analyzing: boolean
  analysisMode: AnalysisMode
  hasAnalysis: boolean
  dispatch: React.Dispatch<LoopSessionAction>
  playheadStore: PlayheadStore
  nextAnalysisRunId: () => number
  isCurrentAnalysisRun: (runId: number) => boolean
  invalidateSeamSync: () => void
  invalidateSnapSeq: () => void
  syncSeamNow: (
    nextStart: number,
    nextEnd: number,
    nextCrossfadeMs: number,
    nextCurve: CrossfadeCurve,
  ) => Promise<boolean>
  bumpSeekSeq: () => void
  isPlayingNow: () => boolean
  playLoopFrom: (fromSec: number) => Promise<boolean>
  setStatus: (next: string | ((prev: string) => string)) => void
  flashStatus: (text: string, durationMs: number) => void
}

export function useAnalysisController({
  audio,
  analyzing,
  analysisMode,
  hasAnalysis,
  dispatch,
  playheadStore,
  nextAnalysisRunId,
  isCurrentAnalysisRun,
  invalidateSeamSync,
  invalidateSnapSeq,
  syncSeamNow,
  bumpSeekSeq,
  isPlayingNow,
  playLoopFrom,
  setStatus,
  flashStatus,
}: UseAnalysisControllerParams) {
  const { t } = useI18n()

  const applyCandidate = useCallback(
    async (candidate: LoopCandidate): Promise<{ ok: boolean; auditionPoint: number }> => {
      invalidateSeamSync()
      invalidateSnapSeq()
      dispatch({ type: 'CANDIDATE_APPLIED', candidate })
      const ok = await syncSeamNow(
        candidate.start,
        candidate.end,
        candidate.crossfadeMs,
        candidate.curve,
      )
      const auditionPoint = defaultAuditionPoint(candidate.start, candidate.end)
      if (ok) {
        bumpSeekSeq()
        playheadStore.set(auditionPoint, Math.max(0, auditionPoint - candidate.start))
      }
      return { ok, auditionPoint }
    },
    [bumpSeekSeq, dispatch, invalidateSeamSync, invalidateSnapSeq, playheadStore, syncSeamNow],
  )

  useEffect(() => {
    let active = true
    let unlisten: (() => void) | undefined
    void onAnalysisProgress((payload) => {
      if (!active) return
      dispatch({
        type: 'ANALYSIS_PROGRESS',
        progress: payload.progress,
        stage: payload.stage,
      })
    })
      .then((fn) => {
        if (!active) fn()
        else unlisten = fn
      })
      .catch(() => undefined)
    return () => {
      active = false
      unlisten?.()
    }
  }, [dispatch])

  const handleSelectCandidate = useCallback(
    async (candidate: LoopCandidate) => {
      const { ok, auditionPoint } = await applyCandidate(candidate)
      if (!ok) return
      if (isPlayingNow()) {
        const played = await playLoopFrom(auditionPoint)
        if (played) setStatus('')
      } else {
        setStatus('')
      }
    },
    [applyCandidate, isPlayingNow, playLoopFrom, setStatus],
  )

  const handleAnalyze = useCallback(
    async (modeOverride?: AnalysisMode) => {
      if (!audio || analyzing) return
      const effectiveMode = modeOverride ?? analysisMode
      const runId = nextAnalysisRunId()
      dispatch({ type: 'ANALYSIS_STARTED', mode: effectiveMode })
      setStatus(t.statusAnalyzingAudio)
      try {
        const result = await analyzeLoops({ mode: effectiveMode })
        if (!isCurrentAnalysisRun(runId)) return
        dispatch({ type: 'ANALYSIS_SUCCEEDED', result })
        if (result.candidates.length > 0) {
          const { ok } = await applyCandidate(result.candidates[0])
          if (ok) setStatus('')
        } else {
          flashStatus(t.statusNoSeamsFound, 4000)
        }
      } catch (error) {
        if (isCurrentAnalysisRun(runId)) {
          const parsed = parseBackendError(error)
          if (parsed.kind === 'cancelled') {
            setStatus(t.statusAnalysisCancelled)
          } else {
            setStatus(`${t.errorAnalysisPrefix}: ${parsed.message}`)
          }
        }
      } finally {
        if (isCurrentAnalysisRun(runId)) {
          dispatch({ type: 'ANALYSIS_STOPPED' })
        }
      }
    },
    [
      analysisMode,
      analyzing,
      applyCandidate,
      audio,
      dispatch,
      flashStatus,
      isCurrentAnalysisRun,
      nextAnalysisRunId,
      setStatus,
      t,
    ],
  )

  const handleChangeAnalysisMode = useCallback(
    (nextMode: AnalysisMode) => {
      if (nextMode === analysisMode) return
      dispatch({ type: 'ANALYSIS_MODE_CHANGED', mode: nextMode })
      if (audio && hasAnalysis && !analyzing) {
        void handleAnalyze(nextMode)
      }
    },
    [analysisMode, analyzing, audio, dispatch, handleAnalyze, hasAnalysis],
  )

  const handleCancelAnalysis = useCallback(async () => {
    nextAnalysisRunId()
    dispatch({ type: 'ANALYSIS_STOPPED' })
    try {
      await cancelAnalysis()
      setStatus(t.statusAnalysisCancelled)
    } catch (error) {
      setStatus(`${t.errorAnalysisPrefix}: ${parseBackendError(error).message}`)
    }
  }, [dispatch, nextAnalysisRunId, setStatus, t])

  return {
    handleSelectCandidate,
    handleAnalyze,
    handleChangeAnalysisMode,
    handleCancelAnalysis,
  }
}
