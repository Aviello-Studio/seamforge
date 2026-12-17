import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  analyzeTransition,
  parseBackendError,
  pausePlayback,
  renderTransitionMix,
} from '../api/backend'
import type {
  AnalysisStageKey,
  AudioSummary,
  TransitionAnalysisResult,
  TransitionCandidate,
  TransitionConfig,
  TransitionPreviewData,
  TransitionRenderParams,
  TransitionStyle,
} from '../api/types'
import { clamp } from './format'
import { useI18n } from './i18n'
import type { PlayheadStore } from './playheadStore'
import { createRequestSeq } from './requestSeq'
import { clampCueSec } from './transitionCues'

const DEFAULT_TRANSITION_CONFIG: TransitionConfig = {
  style: 'eqBassSwap',
  overlapBars: 8,
  enableKeyMatch: true,
  enableTempoRamp: true,
  maxTempoStretchPct: 8,
}

const TRANSITION_AUDITION_LEAD_SEC = 2.5

function computeOverlapSec(
  bars: number,
  bpm: number | null,
  durationA: number,
  durationB: number,
): number {
  const safeBpm = bpm && bpm > 40 ? bpm : 120
  const raw = bars * 4 * (60 / safeBpm)
  const maxSec = Math.max(1, Math.min(durationA * 0.5, durationB * 0.5))
  return clamp(raw, 1, maxSec)
}

export interface UseTransitionStudioOptions {
  audio: AudioSummary | null
  secondaryAudio: AudioSummary | null
  playheadStore: PlayheadStore
  resetTransport: () => void
  bumpSeekSeq: () => void
  playLoopFrom: (fromSec: number) => Promise<boolean>
  onCommitted: () => void
  onStartProgress: (stage: AnalysisStageKey) => void
  onEndProgress: () => void
  setStatus: (next: string | ((prev: string) => string)) => void
  flashStatus: (text: string, durationMs: number) => void
}

export function useTransitionStudio({
  audio,
  secondaryAudio,
  playheadStore,
  resetTransport,
  bumpSeekSeq,
  playLoopFrom,
  onCommitted,
  onStartProgress,
  onEndProgress,
  setStatus,
  flashStatus,
}: UseTransitionStudioOptions) {
  const { t } = useI18n()
  const [config, setConfig] = useState<TransitionConfig>(DEFAULT_TRANSITION_CONFIG)
  const [analysis, setAnalysis] = useState<TransitionAnalysisResult | null>(null)
  const [selectedId, setSelectedId] = useState<number | null>(null)
  const [exitASec, setExitASecState] = useState<number | null>(null)
  const [entryBSec, setEntryBSecState] = useState<number | null>(null)
  const [pitchShiftB, setPitchShiftB] = useState(0)
  const [preview, setPreview] = useState<TransitionPreviewData | null>(null)
  const [analyzing, setAnalyzing] = useState(false)
  const [rendering, setRendering] = useState(false)

  const [analysisSeq] = useState(createRequestSeq)
  const [renderSeq] = useState(createRequestSeq)
  const lastParamsRef = useRef<TransitionRenderParams | null>(null)
  const exitARef = useRef<number | null>(null)
  const entryBRef = useRef<number | null>(null)
  const previewRafRef = useRef<number | null>(null)
  const pendingExitARef = useRef<number | null>(null)
  const pendingEntryBRef = useRef<number | null>(null)
  const labelsRef = useRef(t)

  useLayoutEffect(() => {
    labelsRef.current = t
  }, [t])

  const cancelPendingPreviewRaf = useCallback(() => {
    if (previewRafRef.current !== null) {
      window.cancelAnimationFrame(previewRafRef.current)
      previewRafRef.current = null
    }
    pendingExitARef.current = null
    pendingEntryBRef.current = null
  }, [])

  const flushPreviewCues = useCallback(() => {
    previewRafRef.current = null
    if (pendingExitARef.current !== null) {
      const nextA = pendingExitARef.current
      pendingExitARef.current = null
      setExitASecState(nextA)
    }
    if (pendingEntryBRef.current !== null) {
      const nextB = pendingEntryBRef.current
      pendingEntryBRef.current = null
      setEntryBSecState(nextB)
    }
  }, [])

  const schedulePreviewFlush = useCallback(() => {
    if (previewRafRef.current !== null) return
    if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') {
      flushPreviewCues()
      return
    }
    previewRafRef.current = window.requestAnimationFrame(flushPreviewCues)
  }, [flushPreviewCues])

  useEffect(() => cancelPendingPreviewRaf, [cancelPendingPreviewRaf])

  const setCuePoints = useCallback(
    (nextExitA: number | null, nextEntryB: number | null) => {
      cancelPendingPreviewRaf()
      exitARef.current = nextExitA
      entryBRef.current = nextEntryB
      setExitASecState(nextExitA)
      setEntryBSecState(nextEntryB)
    },
    [cancelPendingPreviewRaf],
  )

  const reset = useCallback(() => {
    analysisSeq.invalidate()
    renderSeq.invalidate()
    lastParamsRef.current = null
    setCuePoints(null, null)
    setAnalysis(null)
    setSelectedId(null)
    setPreview(null)
    setAnalyzing(false)
    setRendering(false)
  }, [analysisSeq, renderSeq, setCuePoints])

  const commitRender = useCallback(
    async (params: TransitionRenderParams): Promise<boolean> => {
      const reqId = renderSeq.next()
      lastParamsRef.current = params
      setRendering(true)
      setStatus(labelsRef.current.mixStatusRendering)
      try {
        await pausePlayback().catch(() => undefined)
        const nextPreview = await renderTransitionMix(params)
        if (!renderSeq.isCurrent(reqId)) return false
        setPreview(nextPreview)
        onCommitted()
        resetTransport()
        bumpSeekSeq()
        playheadStore.set(0, 0)
        setStatus('')
        return true
      } catch (error) {
        if (renderSeq.isCurrent(reqId)) {
          setStatus(`${labelsRef.current.mixErrorPrefix}: ${parseBackendError(error).message}`)
        }
        return false
      } finally {
        if (renderSeq.isCurrent(reqId)) setRendering(false)
      }
    },
    [bumpSeekSeq, onCommitted, playheadStore, renderSeq, resetTransport, setStatus],
  )

  const reRenderLast = useCallback(() => {
    if (lastParamsRef.current && secondaryAudio) {
      void commitRender(lastParamsRef.current)
    }
  }, [commitRender, secondaryAudio])

  const buildParams = useCallback(
    (
      cand: TransitionCandidate,
      cfg: TransitionConfig,
      pitch: number,
      res: TransitionAnalysisResult | null,
      cueOverride?: { exitA?: number; entryB?: number },
    ): TransitionRenderParams => {
      const resolvedExitA = cueOverride?.exitA ?? exitARef.current ?? cand.exitASec
      const resolvedEntryB = cueOverride?.entryB ?? entryBRef.current ?? cand.entryBSec
      return {
        exitASec: audio ? clampCueSec(resolvedExitA, audio.duration) : Math.max(0, resolvedExitA),
        entryBSec: secondaryAudio
          ? clampCueSec(resolvedEntryB, secondaryAudio.duration)
          : Math.max(0, resolvedEntryB),
        overlapSec:
          audio && secondaryAudio
            ? computeOverlapSec(
                cfg.overlapBars,
                res?.bpmA ?? cand.targetBpm ?? res?.bpmB ?? null,
                audio.duration,
                secondaryAudio.duration,
              )
            : cand.overlapSec,
        style: cfg.style,
        enableTempoRamp: cfg.enableTempoRamp,
        pitchShiftB: pitch,
        targetBpm: cfg.enableTempoRamp
          ? (res?.bpmB ?? cand.targetBpm)
          : (res?.bpmA ?? cand.targetBpm),
        bpmA: res?.bpmA ?? null,
        bpmB: res?.bpmB ?? null,
      }
    },
    [audio, secondaryAudio],
  )

  const selectCandidate = useCallback(
    async (cand: TransitionCandidate, analysisOverride?: TransitionAnalysisResult) => {
      const active = analysisOverride ?? analysis
      const nextPitch = config.enableKeyMatch ? clamp(cand.pitchShiftB, -2, 2) : 0
      setSelectedId(cand.id)
      setCuePoints(cand.exitASec, cand.entryBSec)
      setPitchShiftB(nextPitch)
      await commitRender(
        buildParams(cand, config, nextPitch, active, {
          exitA: cand.exitASec,
          entryB: cand.entryBSec,
        }),
      )
    },
    [analysis, buildParams, commitRender, config, setCuePoints],
  )

  const analyze = useCallback(async () => {
    if (!audio || !secondaryAudio || analyzing) return
    const runId = analysisSeq.next()
    setAnalyzing(true)
    onStartProgress('preparing')
    setStatus(labelsRef.current.transitionEmptyAnalyzing)
    try {
      const res = await analyzeTransition(config)
      if (!analysisSeq.isCurrent(runId)) return
      setAnalysis(res)
      if (res.candidates.length > 0) {
        const best = res.candidates[0]
        const nextPitch = config.enableKeyMatch ? clamp(best.pitchShiftB, -2, 2) : 0
        setSelectedId(best.id)
        setCuePoints(best.exitASec, best.entryBSec)
        setPitchShiftB(nextPitch)
        await commitRender(
          buildParams(best, config, nextPitch, res, {
            exitA: best.exitASec,
            entryB: best.entryBSec,
          }),
        )
      } else {
        setSelectedId(null)
        setCuePoints(null, null)
        setPreview(null)
        flashStatus(labelsRef.current.transitionNoResults, 4000)
      }
    } catch (error) {
      if (analysisSeq.isCurrent(runId)) {
        const parsed = parseBackendError(error)
        setStatus(
          parsed.kind === 'cancelled'
            ? labelsRef.current.statusAnalysisCancelled
            : `${labelsRef.current.errorAnalysisPrefix}: ${parsed.message}`,
        )
      }
    } finally {
      if (analysisSeq.isCurrent(runId)) {
        setAnalyzing(false)
        onEndProgress()
      }
    }
  }, [
    analysisSeq,
    analyzing,
    audio,
    buildParams,
    commitRender,
    config,
    flashStatus,
    onEndProgress,
    onStartProgress,
    secondaryAudio,
    setCuePoints,
    setStatus,
  ])

  const updateOption = useCallback(
    (patch: Partial<TransitionConfig>, pitchOverride?: number) => {
      const nextCfg = { ...config, ...patch }
      setConfig(nextCfg)
      const cand = analysis?.candidates.find((c) => c.id === selectedId) ?? null
      const nextPitch =
        pitchOverride !== undefined
          ? clamp(pitchOverride, -2, 2)
          : patch.enableKeyMatch !== undefined
            ? patch.enableKeyMatch
              ? clamp(cand?.pitchShiftB ?? analysis?.recommendedPitchShiftB ?? 0, -2, 2)
              : 0
            : pitchShiftB
      setPitchShiftB(nextPitch)
      if (cand) void commitRender(buildParams(cand, nextCfg, nextPitch, analysis))
    },
    [analysis, buildParams, commitRender, config, pitchShiftB, selectedId],
  )

  const previewExitASec = useCallback(
    (sec: number) => {
      if (!audio) return
      const next = clampCueSec(sec, audio.duration)
      exitARef.current = next
      pendingExitARef.current = next
      schedulePreviewFlush()
    },
    [audio, schedulePreviewFlush],
  )

  const previewEntryBSec = useCallback(
    (sec: number) => {
      if (!secondaryAudio) return
      const next = clampCueSec(sec, secondaryAudio.duration)
      entryBRef.current = next
      pendingEntryBRef.current = next
      schedulePreviewFlush()
    },
    [schedulePreviewFlush, secondaryAudio],
  )

  const setExitASec = useCallback(
    (sec: number) => {
      if (!audio) return
      const next = clampCueSec(sec, audio.duration)
      pendingExitARef.current = null
      if (pendingEntryBRef.current === null && previewRafRef.current !== null) {
        window.cancelAnimationFrame(previewRafRef.current)
        previewRafRef.current = null
      }
      exitARef.current = next
      setExitASecState(next)
      const cand = analysis?.candidates.find((c) => c.id === selectedId) ?? null
      if (cand) {
        void commitRender(buildParams(cand, config, pitchShiftB, analysis, { exitA: next }))
      }
    },
    [analysis, audio, buildParams, commitRender, config, pitchShiftB, selectedId],
  )

  const setEntryBSec = useCallback(
    (sec: number) => {
      if (!secondaryAudio) return
      const next = clampCueSec(sec, secondaryAudio.duration)
      pendingEntryBRef.current = null
      if (pendingExitARef.current === null && previewRafRef.current !== null) {
        window.cancelAnimationFrame(previewRafRef.current)
        previewRafRef.current = null
      }
      entryBRef.current = next
      setEntryBSecState(next)
      const cand = analysis?.candidates.find((c) => c.id === selectedId) ?? null
      if (cand) {
        void commitRender(buildParams(cand, config, pitchShiftB, analysis, { entryB: next }))
      }
    },
    [analysis, buildParams, commitRender, config, pitchShiftB, secondaryAudio, selectedId],
  )

  const changeStyle = useCallback(
    (style: TransitionStyle) => updateOption({ style }),
    [updateOption],
  )

  const changeBars = useCallback(
    (overlapBars: number) => updateOption({ overlapBars }),
    [updateOption],
  )

  const toggleKeyMatch = useCallback(
    () => updateOption({ enableKeyMatch: !config.enableKeyMatch }),
    [config.enableKeyMatch, updateOption],
  )

  const toggleTempoRamp = useCallback(
    () => updateOption({ enableTempoRamp: !config.enableTempoRamp }),
    [config.enableTempoRamp, updateOption],
  )

  const changePitchB = useCallback(
    (pitch: number) => updateOption({}, pitch),
    [updateOption],
  )

  const testTransition = useCallback(async () => {
    if (!preview) return
    const fromSec = Math.max(0, preview.transitionStartSec - TRANSITION_AUDITION_LEAD_SEC)
    if (await playLoopFrom(fromSec)) setStatus('')
  }, [playLoopFrom, preview, setStatus])

  const cancelLocal = useCallback(() => {
    analysisSeq.invalidate()
    setAnalyzing(false)
  }, [analysisSeq])

  const cancelPendingRender = useCallback(() => {
    renderSeq.invalidate()
    setRendering(false)
  }, [renderSeq])

  return {
    config,
    analysis,
    selectedId,
    exitASec,
    entryBSec,
    pitchShiftB,
    preview,
    analyzing,
    rendering,
    reset,
    reRenderLast,
    analyze,
    cancelLocal,
    cancelPendingRender,
    selectCandidate,
    previewExitASec,
    previewEntryBSec,
    setExitASec,
    setEntryBSec,
    changeStyle,
    changeBars,
    toggleKeyMatch,
    toggleTempoRamp,
    changePitchB,
    testTransition,
  }
}
