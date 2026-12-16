import { useCallback, useEffect, useRef, useState } from 'react'
import {
  analyzeMashup,
  parseBackendError,
  pausePlayback,
  renderMashupMix,
} from '../api/backend'
import type {
  AnalysisStageKey,
  AudioSummary,
  BassSource,
  MashupAnalysisResult,
  MashupCandidate,
  MashupConfig,
  MashupPreviewData,
  MashupRenderParams,
} from '../api/types'
import { clamp } from './format'
import { useI18n } from './i18n'
import type { PlayheadStore } from './playheadStore'
import { createRequestSeq } from './requestSeq'

const DEFAULT_MASHUP_CONFIG: MashupConfig = {
  role: 'aBeatBVocal',
  maxPitchShift: 4,
  allowTempoMatch: true,
}

const DEFAULT_MASHUP_PARAMS: MashupRenderParams = {
  role: 'aBeatBVocal',
  targetBpm: 120,
  bpmA: null,
  bpmB: null,
  pitchShiftA: 0,
  pitchShiftB: 0,
  offsetBSec: 0,
  balance: 0.5,
  separationStrength: 0.75,
  duckingDb: 4.5,
  bassSource: 'auto',
}

const MASHUP_DEBOUNCE_MS = 220

export interface UseMashupStudioOptions {
  audio: AudioSummary | null
  secondaryAudio: AudioSummary | null
  playheadStore: PlayheadStore
  resetTransport: () => void
  bumpSeekSeq: () => void
  onCommitted: () => void
  onStartProgress: (stage: AnalysisStageKey) => void
  onEndProgress: () => void
  setStatus: (next: string | ((prev: string) => string)) => void
  flashStatus: (text: string, durationMs: number) => void
}

export function useMashupStudio({
  audio,
  secondaryAudio,
  playheadStore,
  resetTransport,
  bumpSeekSeq,
  onCommitted,
  onStartProgress,
  onEndProgress,
  setStatus,
  flashStatus,
}: UseMashupStudioOptions) {
  const { t } = useI18n()
  const [config, setConfig] = useState<MashupConfig>(DEFAULT_MASHUP_CONFIG)
  const [analysis, setAnalysis] = useState<MashupAnalysisResult | null>(null)
  const [selectedId, setSelectedId] = useState<number | null>(null)
  const [params, setParams] = useState<MashupRenderParams>(DEFAULT_MASHUP_PARAMS)
  const [preview, setPreview] = useState<MashupPreviewData | null>(null)
  const [analyzing, setAnalyzing] = useState(false)
  const [rendering, setRendering] = useState(false)

  const [analysisSeq] = useState(createRequestSeq)
  const [renderSeq] = useState(createRequestSeq)
  const debounceTimerRef = useRef<number | null>(null)
  const dirtyRef = useRef(false)
  const staleRef = useRef(false)
  const latestParamsRef = useRef(params)
  latestParamsRef.current = params
  const labelsRef = useRef(t)
  labelsRef.current = t

  const clearTimer = useCallback(() => {
    if (debounceTimerRef.current !== null) {
      window.clearTimeout(debounceTimerRef.current)
      debounceTimerRef.current = null
    }
  }, [])

  useEffect(() => () => clearTimer(), [clearTimer])

  const reset = useCallback(() => {
    analysisSeq.invalidate()
    renderSeq.invalidate()
    clearTimer()
    dirtyRef.current = false
    staleRef.current = false
    setAnalysis(null)
    setSelectedId(null)
    setPreview(null)
    setAnalyzing(false)
    setRendering(false)
  }, [analysisSeq, clearTimer, renderSeq])

  const commitRender = useCallback(
    async (nextParams: MashupRenderParams, resetTransportOnCommit = true): Promise<boolean> => {
      clearTimer()
      dirtyRef.current = false
      const reqId = renderSeq.next()
      staleRef.current = true
      setRendering(true)
      setStatus(labelsRef.current.mixStatusRendering)
      try {
        if (resetTransportOnCommit) {
          await pausePlayback().catch(() => undefined)
        }
        const nextPreview = await renderMashupMix(nextParams)
        if (!renderSeq.isCurrent(reqId)) return false
        staleRef.current = false
        setPreview(nextPreview)
        onCommitted()
        if (resetTransportOnCommit) {
          resetTransport()
          bumpSeekSeq()
          playheadStore.set(0, 0)
        }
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
    [bumpSeekSeq, clearTimer, onCommitted, playheadStore, renderSeq, resetTransport, setStatus],
  )

  const reRenderLast = useCallback(() => {
    if (preview && secondaryAudio) void commitRender(latestParamsRef.current)
  }, [commitRender, preview, secondaryAudio])

  const paramsFromCandidate = useCallback(
    (cand: MashupCandidate, res: MashupAnalysisResult | null): MashupRenderParams => ({
      ...latestParamsRef.current,
      role: cand.role,
      targetBpm: Math.round(cand.targetBpm * 10) / 10,
      bpmA: res?.bpmA ?? null,
      bpmB: res?.bpmB ?? null,
      pitchShiftA: clamp(cand.pitchShiftA, -6, 6),
      pitchShiftB: clamp(cand.pitchShiftB, -6, 6),
      offsetBSec: cand.offsetBSec,
    }),
    [],
  )

  const selectCandidate = useCallback(
    async (cand: MashupCandidate, analysisOverride?: MashupAnalysisResult) => {
      const active = analysisOverride ?? analysis
      setSelectedId(cand.id)
      setConfig((prev) => ({ ...prev, role: cand.role }))
      const next = paramsFromCandidate(cand, active)
      latestParamsRef.current = next
      setParams(next)
      await commitRender(next)
    },
    [analysis, commitRender, paramsFromCandidate],
  )

  const analyze = useCallback(async () => {
    if (!audio || !secondaryAudio || analyzing) return
    const runId = analysisSeq.next()
    setAnalyzing(true)
    onStartProgress('preparing')
    setStatus(labelsRef.current.mashupEmptyAnalyzing)
    try {
      const res = await analyzeMashup(config)
      if (!analysisSeq.isCurrent(runId)) return
      setAnalysis(res)
      if (res.candidates.length > 0) {
        const best = res.candidates[0]
        setSelectedId(best.id)
        const next = paramsFromCandidate(best, res)
        latestParamsRef.current = next
        setParams(next)
        await commitRender(next)
      } else {
        setSelectedId(null)
        setPreview(null)
        flashStatus(labelsRef.current.mashupNoResults, 4000)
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
    commitRender,
    config,
    flashStatus,
    onEndProgress,
    onStartProgress,
    paramsFromCandidate,
    secondaryAudio,
    setStatus,
  ])

  const updateParams = useCallback(
    (patch: Partial<MashupRenderParams>, mode: 'immediate' | 'debounced' = 'immediate') => {
      const next: MashupRenderParams = { ...latestParamsRef.current, ...patch }
      const nextRole = patch.role
      if (nextRole !== undefined) setConfig((prev) => ({ ...prev, role: nextRole }))
      latestParamsRef.current = next
      setParams(next)
      if (!secondaryAudio || (!preview && selectedId === null)) return
      if (mode === 'immediate') {
        void commitRender(next)
      } else {
        clearTimer()
        dirtyRef.current = true
        staleRef.current = true
        debounceTimerRef.current = window.setTimeout(() => {
          debounceTimerRef.current = null
          void commitRender(latestParamsRef.current)
        }, MASHUP_DEBOUNCE_MS)
      }
    },
    [clearTimer, commitRender, preview, secondaryAudio, selectedId],
  )

  const commitPending = useCallback(() => {
    if (dirtyRef.current) void commitRender(latestParamsRef.current)
  }, [commitRender])

  const isPending = useCallback(() => staleRef.current, [])
  const flushNow = useCallback(async () => {
    if (!staleRef.current) return true
    return commitRender(latestParamsRef.current, false)
  }, [commitRender])

  const cancelLocal = useCallback(() => {
    analysisSeq.invalidate()
    setAnalyzing(false)
  }, [analysisSeq])

  const cancelPendingRender = useCallback(() => {
    clearTimer()
    renderSeq.invalidate()
    dirtyRef.current = false
    staleRef.current = false
    setRendering(false)
  }, [clearTimer, renderSeq])

  return {
    config,
    analysis,
    selectedId,
    params,
    preview,
    analyzing,
    rendering,
    reset,
    reRenderLast,
    analyze,
    cancelLocal,
    cancelPendingRender,
    selectCandidate,
    updateParams,
    commitPending,
    changeBassSource: (bassSource: BassSource) => updateParams({ bassSource }, 'immediate'),
    isPending,
    flushNow,
  }
}
