import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  cancelAnalysis,
  clearSecondaryAudio,
  isSupportedAudioPath,
  loadSecondaryAudio,
  onAnalysisProgress,
  parseBackendError,
  pausePlayback,
  pickAudioFile,
  swapTracks,
} from '../api/backend'
import type { AnalysisStageKey, AudioSummary } from '../api/types'
import { useI18n } from './i18n'
import type { PlayheadStore } from './playheadStore'
import { createRequestSeq } from './requestSeq'
import { useTransitionStudio } from './useTransitionStudio'

export type StudioMode = 'loop' | 'transition'

export interface UseMixStudioOptions {
  audio: AudioSummary | null
  playheadStore: PlayheadStore
  resetTransport: () => void
  bumpSeekSeq: () => void
  playLoopFrom: (fromSec: number) => Promise<boolean>
  resyncLoopOnReturn: () => Promise<boolean>
  cancelLoopWork: () => Promise<boolean>
  onPrimaryTrackSwapped?: (nextAudio: AudioSummary) => void
  setStatus: (next: string | ((prev: string) => string)) => void
  flashStatus: (text: string, durationMs: number) => void
}

export function useMixStudio({
  audio,
  playheadStore,
  resetTransport,
  bumpSeekSeq,
  playLoopFrom,
  resyncLoopOnReturn,
  cancelLoopWork,
  onPrimaryTrackSwapped,
  setStatus,
  flashStatus,
}: UseMixStudioOptions) {
  const { t } = useI18n()
  const [studioMode, setStudioModeState] = useState<StudioMode>('loop')

  const [secondaryAudio, setSecondaryAudio] = useState<AudioSummary | null>(null)
  const [isLoadingSecondary, setIsLoadingSecondary] = useState(false)
  const [secondaryLoadError, setSecondaryLoadError] = useState<string | null>(null)
  const [mixProgress, setMixProgress] = useState(0)
  const [mixProgressStage, setMixProgressStage] = useState<AnalysisStageKey | ''>('')

  const [secondarySeq] = useState(createRequestSeq)
  const [modeSeq] = useState(createRequestSeq)
  const swappingRef = useRef(false)
  const lastCommittedModeRef = useRef<StudioMode | null>('loop')
  const labelsRef = useRef(t)
  useLayoutEffect(() => {
    labelsRef.current = t
  }, [t])

  const onStartProgress = useCallback((stage: AnalysisStageKey) => {
    setMixProgress(0.03)
    setMixProgressStage(stage)
  }, [])

  const onEndProgress = useCallback(() => {
    setMixProgress(0)
    setMixProgressStage('')
  }, [])

  const markLoopCommitted = useCallback(() => {
    lastCommittedModeRef.current = 'loop'
  }, [])

  const markTransitionCommitted = useCallback(() => {
    lastCommittedModeRef.current = 'transition'
  }, [])

  const transition = useTransitionStudio({
    audio,
    secondaryAudio,
    playheadStore,
    resetTransport,
    bumpSeekSeq,
    playLoopFrom,
    onCommitted: markTransitionCommitted,
    onStartProgress,
    onEndProgress,
    setStatus,
    flashStatus,
  })

  const mixBusy = transition.analyzing
  useEffect(() => {
    if (!mixBusy) return
    let active = true
    let unlisten: (() => void) | undefined
    void onAnalysisProgress((payload) => {
      if (!active) return
      setMixProgress(payload.progress)
      setMixProgressStage(payload.stage)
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
  }, [mixBusy])

  const resetMixResults = useCallback(() => {
    transition.reset()
    onEndProgress()
  }, [onEndProgress, transition.reset])

  const handleResetOnProjectClear = useCallback(() => {
    modeSeq.invalidate()
    secondarySeq.invalidate()
    resetMixResults()
    setSecondaryAudio(null)
    setIsLoadingSecondary(false)
    setSecondaryLoadError(null)
    setStudioModeState('loop')
    lastCommittedModeRef.current = null
  }, [modeSeq, resetMixResults, secondarySeq])

  const handleResetOnPrimaryTrackReplaced = useCallback(() => {
    resetMixResults()
    lastCommittedModeRef.current = null
  }, [resetMixResults])

  const setStudioMode = useCallback(
    async (nextMode: StudioMode) => {
      if (nextMode === studioMode) return
      const seq = modeSeq.next()
      const hadMixAnalysis = transition.analyzing
      const hadPendingMix = transition.rendering
      transition.cancelLocal()
      transition.cancelPendingRender()
      onEndProgress()
      const hadPendingLoop = await cancelLoopWork()
      if (hadPendingLoop || hadPendingMix) {
        lastCommittedModeRef.current = null
      }
      if (hadMixAnalysis) {
        await cancelAnalysis().catch(() => undefined)
      }
      await pausePlayback().catch(() => undefined)
      if (!modeSeq.isCurrent(seq)) return
      resetTransport()
      setStudioModeState(nextMode)
      if (nextMode === 'loop' && lastCommittedModeRef.current !== 'loop' && audio) {
        const ok = await resyncLoopOnReturn()
        if (modeSeq.isCurrent(seq) && ok) {
          lastCommittedModeRef.current = 'loop'
        }
      } else if (nextMode === 'transition' && lastCommittedModeRef.current !== 'transition') {
        transition.reRenderLast()
      }
    },
    [
      audio,
      cancelLoopWork,
      modeSeq,
      onEndProgress,
      resetTransport,
      resyncLoopOnReturn,
      studioMode,
      transition.analyzing,
      transition.cancelLocal,
      transition.cancelPendingRender,
      transition.reRenderLast,
      transition.rendering,
    ],
  )

  const loadTrackBFromPath = useCallback(
    async (path: string) => {
      if (!isSupportedAudioPath(path)) {
        setSecondaryLoadError(labelsRef.current.errorUnsupportedFormat)
        return
      }
      const reqId = secondarySeq.next()
      setIsLoadingSecondary(true)
      setSecondaryLoadError(null)
      setStatus(labelsRef.current.mixTrackBLoading)
      try {
        await pausePlayback().catch(() => undefined)
        const summary = await loadSecondaryAudio(path)
        if (!secondarySeq.isCurrent(reqId)) return
        lastCommittedModeRef.current = null
        resetMixResults()
        resetTransport()
        setSecondaryAudio(summary)
        setStatus('')
      } catch (error) {
        if (!secondarySeq.isCurrent(reqId)) return
        const parsed = parseBackendError(error)
        if (parsed.kind !== 'cancelled') {
          const msg = parsed.message || labelsRef.current.errorDecodeFailed
          setSecondaryLoadError(msg)
          setStatus(`${labelsRef.current.mixErrorLoadBPrefix}: ${msg}`)
        }
      } finally {
        if (secondarySeq.isCurrent(reqId)) setIsLoadingSecondary(false)
      }
    },
    [resetMixResults, resetTransport, secondarySeq, setStatus],
  )

  const handleLoadTrackB = useCallback(async () => {
    if (isLoadingSecondary) return
    try {
      const path = await pickAudioFile({
        title: labelsRef.current.mixDialogOpenTrackBTitle,
        allMediaFilter: labelsRef.current.dialogFilterAllMedia,
        audioFilter: labelsRef.current.dialogFilterAudio,
        videoFilter: labelsRef.current.dialogFilterVideo,
      })
      if (path) await loadTrackBFromPath(path)
    } catch (error) {
      setSecondaryLoadError(
        `${labelsRef.current.errorOpenDialogPrefix}: ${parseBackendError(error).message}`,
      )
    }
  }, [isLoadingSecondary, loadTrackBFromPath])

  const handleClearTrackB = useCallback(async () => {
    secondarySeq.invalidate()
    lastCommittedModeRef.current = null
    resetMixResults()
    resetTransport()
    try {
      await clearSecondaryAudio()
    } catch (error) {
      setStatus(`${labelsRef.current.mixErrorPrefix}: ${parseBackendError(error).message}`)
    }
    setSecondaryAudio(null)
    setSecondaryLoadError(null)
  }, [resetMixResults, resetTransport, secondarySeq, setStatus])

  const handleSwapTracks = useCallback(async () => {
    if (!audio || !secondaryAudio || isLoadingSecondary || swappingRef.current) return
    swappingRef.current = true
    const reqId = secondarySeq.next()
    setSecondaryLoadError(null)
    try {
      await pausePlayback().catch(() => undefined)
      const [nextA, nextB] = await swapTracks()
      if (!secondarySeq.isCurrent(reqId)) return
      lastCommittedModeRef.current = null
      resetMixResults()
      resetTransport()
      playheadStore.set(0, 0)
      onPrimaryTrackSwapped?.(nextA)
      setSecondaryAudio(nextB)
      flashStatus(labelsRef.current.mixStatusSwapped, 2400)
    } catch (error) {
      if (secondarySeq.isCurrent(reqId)) {
        setStatus(`${labelsRef.current.mixErrorPrefix}: ${parseBackendError(error).message}`)
      }
    } finally {
      swappingRef.current = false
    }
  }, [
    audio,
    flashStatus,
    isLoadingSecondary,
    onPrimaryTrackSwapped,
    playheadStore,
    resetMixResults,
    resetTransport,
    secondaryAudio,
    secondarySeq,
    setStatus,
  ])

  const handleCancelMixAnalysis = useCallback(async () => {
    transition.cancelLocal()
    onEndProgress()
    try {
      await cancelAnalysis()
      setStatus(labelsRef.current.statusAnalysisCancelled)
    } catch (error) {
      setStatus(`${labelsRef.current.errorAnalysisPrefix}: ${parseBackendError(error).message}`)
    }
  }, [onEndProgress, setStatus, transition.cancelLocal])

  return {
    studioMode,
    setStudioMode,
    secondaryAudio,
    isLoadingSecondary,
    secondaryLoadError,
    mixProgress,
    mixProgressStage,
    transition,
    markLoopCommitted,
    loadTrackBFromPath,
    handleLoadTrackB,
    handleClearTrackB,
    handleSwapTracks,
    handleResetOnProjectClear,
    handleResetOnPrimaryTrackReplaced,
    handleCancelMixAnalysis,
  }
}
