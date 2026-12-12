import { useCallback, useEffect, useRef, useState } from 'react'
import {
  analyzeLoops,
  applyTrim,
  auditionSeam,
  cancelAnalysis,
  cancelTrim,
  clearAudio,
  exportLoop,
  getPlaybackState,
  isSupportedAudioPath,
  isTauriRuntime,
  isVideoPath,
  loadAudio,
  onAnalysisProgress,
  onFileDrop,
  parseBackendError,
  pausePlayback,
  pickAudioFile,
  pickSaveWavPath,
  playLoop,
  playTrimPreview,
  seekPlayback,
  setPlaybackVolume,
  snapToZeroCrossing,
} from './api/backend'
import type {
  AnalysisMode,
  CrossfadeCurve,
  ExportMode,
  LoopCandidate,
  PlaybackMode,
  PlaybackState,
  WavFormat,
} from './api/types'
import { CandidateSidebar } from './components/CandidateSidebar'
import { ConfirmDialog } from './components/ConfirmDialog'
import { EmptyDropzone } from './components/EmptyDropzone'
import { SeamInspector } from './components/SeamInspector'
import { ShortcutsDialog } from './components/ShortcutsDialog'
import { TitleBar } from './components/TitleBar'
import { TransportBar } from './components/TransportBar'
import { TrimModal } from './components/TrimModal'
import { WaveformCanvas } from './components/WaveformCanvas'
import {
  computeMaxCrossfadeMs,
  DEFAULT_AUDITION_LEAD_SEC,
  DEFAULT_CROSSFADE_MS,
  MIN_CROSSFADE_MS,
  MIN_LOOP_GAP_SEC,
} from './lib/analysis'
import { isTextEditableTarget } from './lib/dom'
import { clamp, defaultExportFileName } from './lib/format'
import { interpolate, useI18n } from './lib/i18n'
import { useLoopSession } from './lib/useLoopSession'

type ConfirmAction =
  | { type: 'clear' }
  | { type: 'replace'; path: string; fileName: string }

function fileNameFromPath(path: string): string {
  const parts = path.split(/[\\/]/)
  return parts[parts.length - 1] || path
}

function defaultAuditionPoint(loopStart: number, loopEnd: number): number {
  return Math.max(
    loopStart,
    loopEnd - Math.min(DEFAULT_AUDITION_LEAD_SEC, (loopEnd - loopStart) * 0.35),
  )
}

function readSavedVolume(): number {
  try {
    const saved = window.localStorage.getItem('seamforge.volume')
    const parsed = saved === null ? Number.NaN : Number(saved)
    return Number.isFinite(parsed) ? clamp(parsed, 0, 1) : 0.85
  } catch {
    // localStorage may be unavailable in restricted webview contexts.
    return 0.85
  }
}

function readSavedMuted(): boolean {
  try {
    return window.localStorage.getItem('seamforge.muted') === '1'
  } catch {
    // localStorage may be unavailable in restricted webview contexts.
    return false
  }
}

function App() {
  const { t } = useI18n()
  const tRef = useRef(t)
  tRef.current = t

  const [confirmAction, setConfirmAction] = useState<ConfirmAction | null>(null)
  const [isDragging, setIsDragging] = useState(false)
  const [showBeats, setShowBeats] = useState(true)
  const [showShortcuts, setShowShortcuts] = useState(false)

  const [isPlaying, setIsPlaying] = useState(false)
  const [playbackMode, setPlaybackMode] = useState<PlaybackMode>('idle')
  const [audioAvailable, setAudioAvailable] = useState(true)
  const [audioError, setAudioError] = useState<string | null>(null)
  const [volume, setVolume] = useState<number>(readSavedVolume)
  const [muted, setMuted] = useState<boolean>(readSavedMuted)
  const [exportMode, setExportMode] = useState<ExportMode>('loopOnly')
  const [exportFormat, setExportFormat] = useState<WavFormat>('pcm24')
  const [exporting, setExporting] = useState(false)
  const [statusText, setStatusText] = useState('')

  const statusTimerRef = useRef<number | null>(null)
  const playheadRef = useRef(0)
  const loopOffsetRef = useRef(0)
  const playbackSeekSeqRef = useRef(0)
  const pendingTrimSeekRef = useRef<number | null>(null)
  const trimSeekInFlightRef = useRef(false)

  const clearStatusTimer = useCallback(() => {
    if (statusTimerRef.current !== null) {
      window.clearTimeout(statusTimerRef.current)
      statusTimerRef.current = null
    }
  }, [])

  const setStatus = useCallback(
    (text: string) => {
      clearStatusTimer()
      setStatusText(text)
    },
    [clearStatusTimer],
  )

  const flashStatus = useCallback(
    (text: string, durationMs = 3500) => {
      clearStatusTimer()
      setStatusText(text)
      if (durationMs > 0) {
        statusTimerRef.current = window.setTimeout(() => {
          statusTimerRef.current = null
          setStatusText('')
        }, durationMs)
      }
    },
    [clearStatusTimer],
  )

  const handleSeamSyncError = useCallback(
    (message: string) => {
      setStatus(`${tRef.current.errorSeamRecalcPrefix}: ${message}`)
    },
    [setStatus],
  )

  const {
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
  } = useLoopSession(handleSeamSyncError)

  const {
    audio,
    pendingAudio,
    isLoadingFile,
    loadError,
    start,
    end,
    crossfadeMs,
    curve,
    seamPreview,
    analyzing,
    analysisMode,
    progress,
    progressStage,
    analysis,
    selectedCandidateId,
  } = session

  // Bounds drags and region selections commit a full render on pointer-up with the final
  // bounds, so playback never starts from a render left stale by preview-only debounced syncs.
  const handleBoundsCommit = useCallback(
    (nextStart: number, nextEnd: number) => {
      const fadeMs = clamp(crossfadeMs, MIN_CROSSFADE_MS, computeMaxCrossfadeMs(nextStart, nextEnd))
      void syncSeamNow(nextStart, nextEnd, fadeMs, curve)
    },
    [crossfadeMs, curve, syncSeamNow],
  )

  const applyPlaybackState = useCallback((state: PlaybackState) => {
    playbackSeekSeqRef.current += 1
    setIsPlaying(state.playing)
    setPlaybackMode(state.mode)
    setAudioAvailable(state.audioAvailable)
    setAudioError(state.audioError ?? null)
    playheadRef.current = state.positionSec
    loopOffsetRef.current = state.loopOffsetSec
  }, [])

  const applyCandidate = useCallback(
    async (candidate: LoopCandidate) => {
      invalidateSeamSync()
      dispatch({ type: 'CANDIDATE_APPLIED', candidate })
      await syncSeamNow(candidate.start, candidate.end, candidate.crossfadeMs, candidate.curve)
      const auditionPoint = defaultAuditionPoint(candidate.start, candidate.end)
      playbackSeekSeqRef.current += 1
      playheadRef.current = auditionPoint
      loopOffsetRef.current = Math.max(0, auditionPoint - candidate.start)
      return auditionPoint
    },
    [dispatch, invalidateSeamSync, syncSeamNow],
  )

  useEffect(() => {
    return () => {
      clearStatusTimer()
    }
  }, [clearStatusTimer])

  useEffect(() => {
    // Volume sync runs on mount and slider ticks; ignore backend errors when audio is unavailable.
    void setPlaybackVolume(muted ? 0 : volume).catch(() => undefined)
    try {
      window.localStorage.setItem('seamforge.volume', volume.toFixed(2))
    } catch {
      // Ignore storage quota or restricted-context failures.
    }
  }, [muted, volume])

  useEffect(() => {
    try {
      window.localStorage.setItem('seamforge.muted', muted ? '1' : '0')
    } catch {
      // Ignore storage quota or restricted-context failures.
    }
  }, [muted])

  const handleChangeVolume = (nextVolume: number) => {
    const clamped = clamp(nextVolume, 0, 1)
    setVolume(clamped)
    if (clamped > 0) setMuted(false)
  }

  const handleToggleMute = useCallback(() => {
    setMuted((prev) => {
      if (prev && volume <= 0.001) setVolume(0.5)
      return !prev
    })
  }, [volume])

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
    }).then((fn) => {
      if (!active) fn()
      else unlisten = fn
    })
    return () => {
      active = false
      unlisten?.()
    }
  }, [dispatch])

  // Poll playhead into refs so playback does not re-render App on every tick.
  useEffect(() => {
    if (!isPlaying || !isTauriRuntime()) return
    let stopped = false
    let timerId = 0

    const poll = async () => {
      if (stopped) return
      const seqBefore = playbackSeekSeqRef.current
      try {
        const state = await getPlaybackState()
        if (stopped) return
        setAudioAvailable(state.audioAvailable)
        setAudioError(state.audioError ?? null)
        // Skip applying stale positions when a user seek or state change occurred mid-poll.
        if (seqBefore === playbackSeekSeqRef.current) {
          playheadRef.current = state.positionSec
          loopOffsetRef.current = state.loopOffsetSec
          if (!state.playing) {
            setIsPlaying(false)
            setPlaybackMode(state.mode)
            return
          }
        }
      } catch {
        // Transient IPC poll failures self-heal on the next tick.
      }
      if (!stopped) {
        timerId = window.setTimeout(() => void poll(), 24)
      }
    }

    void poll()
    return () => {
      stopped = true
      window.clearTimeout(timerId)
    }
  }, [isPlaying])

  const openPath = useCallback(
    async (path: string) => {
      if (!isSupportedAudioPath(path)) {
        dispatch({ type: 'LOAD_ERROR_SET', error: t.errorUnsupportedFormat })
        return
      }
      // Best-effort cleanup of prior analysis and playback before opening a new file.
      if (analyzing) {
        nextAnalysisRunId()
        dispatch({ type: 'ANALYSIS_STOPPED' })
        await cancelAnalysis().catch(() => undefined)
      }
      await pausePlayback().catch(() => undefined)
      pendingTrimSeekRef.current = null
      playbackSeekSeqRef.current += 1
      setIsPlaying(false)
      setPlaybackMode('idle')
      dispatch({ type: 'FILE_LOAD_STARTED' })
      setStatus(isVideoPath(path) ? t.statusExtractingVideo : t.statusDecodingAudio)
      try {
        const summary = await loadAudio(path)
        playbackSeekSeqRef.current += 1
        playheadRef.current = 0
        dispatch({ type: 'FILE_LOAD_SUCCEEDED', summary })
        setStatus(interpolate(t.statusOpenedHint, { fileName: summary.fileName }))
      } catch (error) {
        const parsed = parseBackendError(error)
        const message = parsed.message || t.errorDecodeFailed
        dispatch({ type: 'FILE_LOAD_FAILED', error: message })
        setStatus(`${t.errorLoadPrefix}: ${message}`)
      }
    },
    [analyzing, dispatch, nextAnalysisRunId, setStatus, t],
  )

  const handleOpenFile = useCallback(async () => {
    if (isLoadingFile) return
    try {
      const path = await pickAudioFile({
        title: t.dialogOpenTitle,
        allMediaFilter: t.dialogFilterAllMedia,
        audioFilter: t.dialogFilterAudio,
        videoFilter: t.dialogFilterVideo,
      })
      if (path) await openPath(path)
    } catch (error) {
      dispatch({
        type: 'LOAD_ERROR_SET',
        error: `${t.errorOpenDialogPrefix}: ${parseBackendError(error).message}`,
      })
    }
  }, [dispatch, isLoadingFile, openPath, t])

  const handleClearProject = async () => {
    nextAnalysisRunId()
    invalidateSeamSync()
    pendingTrimSeekRef.current = null
    playbackSeekSeqRef.current += 1
    setIsPlaying(false)
    setPlaybackMode('idle')
    let clearError: string | null = null
    try {
      await clearAudio()
    } catch (error) {
      clearError = parseBackendError(error).message
    }
    playheadRef.current = 0
    loopOffsetRef.current = 0
    dispatch({ type: 'PROJECT_CLEARED' })
    setStatus(clearError || t.statusReady)
  }

  const handleConfirmAction = async () => {
    const action = confirmAction
    if (!action) return
    setConfirmAction(null)
    if (action.type === 'clear') {
      await handleClearProject()
    } else {
      await openPath(action.path)
    }
  }

  const fileDropHandlerRef = useRef<(paths: string[]) => void>(() => undefined)
  fileDropHandlerRef.current = (paths: string[]) => {
    setIsDragging(false)
    if (isLoadingFile) return
    const first = paths[0]
    if (!first) return
    if (!isSupportedAudioPath(first)) {
      const message = t.errorUnsupportedFormat
      if (!audio) dispatch({ type: 'LOAD_ERROR_SET', error: message })
      setStatus(message)
      return
    }
    if (audio || pendingAudio) {
      setConfirmAction({
        type: 'replace',
        path: first,
        fileName: fileNameFromPath(first),
      })
    } else {
      void openPath(first)
    }
  }

  useEffect(() => {
    let active = true
    let unlisten: (() => void) | undefined
    void onFileDrop({
      onEnter: () => setIsDragging(true),
      onLeave: () => setIsDragging(false),
      onDrop: (paths) => fileDropHandlerRef.current(paths),
    }).then((fn) => {
      if (!active) fn()
      else unlisten = fn
    })
    return () => {
      active = false
      unlisten?.()
    }
  }, [])

  const handleCancelTrim = async () => {
    // Best-effort teardown when dismissing the trim modal.
    pendingTrimSeekRef.current = null
    playbackSeekSeqRef.current += 1
    await pausePlayback().catch(() => undefined)
    await cancelTrim().catch(() => undefined)
    setIsPlaying(false)
    setPlaybackMode('idle')
    dispatch({ type: 'TRIM_CANCELLED' })
    setStatus(audio ? t.statusTrimCancelled : t.statusReady)
    // Staging the dropped file cleared the backend's rendered loop; restore it for the
    // remaining active audio so transport playback keeps working after cancelling the trim.
    if (audio) {
      void syncSeamNow(start, end, effectiveCrossfadeMs, curve)
    }
  }

  const handleConfirmTrim = async (trimStart: number, trimEnd: number) => {
    // Best-effort pause of trim preview before applying the trim.
    pendingTrimSeekRef.current = null
    playbackSeekSeqRef.current += 1
    await pausePlayback().catch(() => undefined)
    setIsPlaying(false)
    setPlaybackMode('idle')
    try {
      const trimmed = await applyTrim(trimStart, trimEnd)
      invalidateSeamSync()
      dispatch({ type: 'TRIM_APPLIED', audio: trimmed })
      playheadRef.current = 0
      loopOffsetRef.current = 0
      setStatus('')
      await syncSeamNow(0, trimmed.duration, DEFAULT_CROSSFADE_MS, 'equalPower')
    } catch (error) {
      setStatus(`${t.errorTrimPrefix}: ${parseBackendError(error).message}`)
    }
  }

  const handleSelectCandidate = useCallback(
    async (candidate: LoopCandidate) => {
      const auditionPoint = await applyCandidate(candidate)
      if (isPlaying) {
        try {
          const state = await playLoop(auditionPoint)
          applyPlaybackState(state)
          setStatus('')
        } catch (error) {
          setStatus(`${t.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
        }
      } else {
        setStatus('')
      }
    },
    [applyCandidate, applyPlaybackState, isPlaying, setStatus, t],
  )

  const handleAnalyze = async (modeOverride?: AnalysisMode) => {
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
        await applyCandidate(result.candidates[0])
        setStatus('')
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
  }

  const handleChangeAnalysisMode = (nextMode: AnalysisMode) => {
    if (nextMode === analysisMode) return
    dispatch({ type: 'ANALYSIS_MODE_CHANGED', mode: nextMode })
    if (audio && analysis !== null && !analyzing) {
      void handleAnalyze(nextMode)
    }
  }

  const handleCancelAnalysis = async () => {
    nextAnalysisRunId()
    dispatch({ type: 'ANALYSIS_STOPPED' })
    try {
      await cancelAnalysis()
      setStatus(t.statusAnalysisCancelled)
    } catch (error) {
      setStatus(`${t.errorAnalysisPrefix}: ${parseBackendError(error).message}`)
    }
  }

  const handleChangeStart = (nextStart: number) => {
    updateBounds(Math.min(nextStart, end - MIN_LOOP_GAP_SEC), end)
  }

  const handleChangeEnd = (nextEnd: number) => {
    updateBounds(start, Math.max(nextEnd, start + MIN_LOOP_GAP_SEC))
  }

  const handleSnapBoundary = async (which: 'start' | 'end') => {
    if (!audio) return
    try {
      const snapped = await snapToZeroCrossing(which === 'start' ? start : end, which === 'end')
      if (which === 'start') handleChangeStart(snapped)
      else handleChangeEnd(snapped)
      flashStatus(t.statusSnappedZeroCrossing, 2200)
    } catch (error) {
      flashStatus(`${t.errorSnapPrefix}: ${parseBackendError(error).message}`, 4000)
    }
  }

  const handleChangeCrossfade = (ms: number) => {
    const clamped = clamp(ms, MIN_CROSSFADE_MS, maxCrossfadeMs)
    dispatch({ type: 'CROSSFADE_CHANGED', crossfadeMs: clamped })
    scheduleSeamSync(start, end, clamped, curve)
  }

  const handleChangeCurve = (nextCurve: CrossfadeCurve) => {
    if (nextCurve === curve) return
    dispatch({ type: 'CURVE_CHANGED', curve: nextCurve })
    void syncSeamNow(start, end, effectiveCrossfadeMs, nextCurve)
  }

  const handleTogglePlay = useCallback(async () => {
    if (!audio) return
    try {
      if (isPlaying && playbackMode === 'loop') {
        applyPlaybackState(await pausePlayback())
      } else {
        // Preview-only boundary syncs leave the committed render stale; finish it before playing.
        if (isSeamRenderPending()) {
          await syncSeamNow(start, end, effectiveCrossfadeMs, curve)
        }
        const from =
          playheadRef.current >= start && playheadRef.current < end
            ? playheadRef.current
            : defaultAuditionPoint(start, end)
        applyPlaybackState(await playLoop(from))
      }
    } catch (error) {
      setStatus(`${t.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
    }
  }, [applyPlaybackState, audio, end, isPlaying, isSeamRenderPending, playbackMode, setStatus, start, effectiveCrossfadeMs, curve, syncSeamNow, t])

  const handleAuditionSeam = useCallback(async () => {
    if (!audio) return
    try {
      // Preview-only boundary syncs leave the committed render stale; finish it before auditioning.
      if (isSeamRenderPending()) {
        await syncSeamNow(start, end, effectiveCrossfadeMs, curve)
      }
      applyPlaybackState(await auditionSeam(DEFAULT_AUDITION_LEAD_SEC))
      setStatus('')
    } catch (error) {
      flashStatus(`${t.errorAuditionPrefix}: ${parseBackendError(error).message}`, 4500)
    }
  }, [applyPlaybackState, audio, flashStatus, isSeamRenderPending, setStatus, start, effectiveCrossfadeMs, curve, syncSeamNow, t])

  const handleSeek = async (timeSec: number) => {
    if (!audio) return
    const clamped = clamp(timeSec, start, end)
    const seq = ++playbackSeekSeqRef.current
    playheadRef.current = clamped
    loopOffsetRef.current = clamp(clamped - start, 0, Math.max(0, loopDuration))
    if (isPlaying && playbackMode === 'loop') {
      try {
        const state = await seekPlayback(clamped)
        if (seq === playbackSeekSeqRef.current) {
          playheadRef.current = state.positionSec
          loopOffsetRef.current = state.loopOffsetSec
        }
      } catch (error) {
        setStatus(`${t.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
      }
    }
  }

  const flushPendingTrimSeek = useCallback(async () => {
    if (trimSeekInFlightRef.current) return
    trimSeekInFlightRef.current = true
    try {
      while (pendingTrimSeekRef.current !== null) {
        const target = pendingTrimSeekRef.current
        pendingTrimSeekRef.current = null
        const seq = playbackSeekSeqRef.current
        const state = await seekPlayback(target)
        if (pendingTrimSeekRef.current === null && seq === playbackSeekSeqRef.current) {
          playheadRef.current = state.positionSec
          loopOffsetRef.current = state.loopOffsetSec
        }
      }
    } catch (error) {
      setStatus(`${tRef.current.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
    } finally {
      trimSeekInFlightRef.current = false
    }
  }, [setStatus])

  const handleTrimSeekPreview = useCallback(
    (positionSec: number) => {
      playbackSeekSeqRef.current += 1
      playheadRef.current = positionSec
      if (isPlaying && playbackMode === 'trim') {
        pendingTrimSeekRef.current = positionSec
        void flushPendingTrimSeek()
      }
    },
    [flushPendingTrimSeek, isPlaying, playbackMode],
  )

  const handleTrimPlayPreview = async (trimStart: number, trimEnd: number, fromSec?: number) => {
    try {
      pendingTrimSeekRef.current = null
      applyPlaybackState(await playTrimPreview(trimStart, trimEnd, fromSec ?? trimStart))
    } catch (error) {
      setStatus(`${t.errorAuditionPrefix}: ${parseBackendError(error).message}`)
    }
  }

  const handleTrimPausePreview = async () => {
    try {
      pendingTrimSeekRef.current = null
      applyPlaybackState(await pausePlayback())
    } catch (error) {
      playbackSeekSeqRef.current += 1
      setIsPlaying(false)
      setStatus(`${t.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
    }
  }

  const handleExport = useCallback(async () => {
    if (!audio || exporting) return
    try {
      const outputPath = await pickSaveWavPath(defaultExportFileName(audio.fileName), {
        title: t.dialogSaveTitle,
        wavFilter: t.dialogFilterWav,
      })
      if (!outputPath) {
        setStatus(t.statusExportCancelled)
        return
      }
      setExporting(true)
      setStatus(t.statusExportWriting)
      const result = await exportLoop(outputPath, exportFormat, exportMode)
      if (result.files.length > 1) {
        const names = result.files.map(fileNameFromPath).join(' + ')
        flashStatus(interpolate(t.statusExportSavedSplit, { files: names }), 5500)
      } else if (exportMode === 'taggedWav') {
        const savedName = fileNameFromPath(result.files[0] ?? outputPath)
        flashStatus(
          interpolate(t.statusExportSavedTagged, {
            fileName: savedName,
            loopStart: result.loopStartSample,
            loopLength: result.loopLengthSamples,
          }),
          5500,
        )
      } else {
        const savedName = fileNameFromPath(result.files[0] ?? outputPath)
        flashStatus(interpolate(t.statusExportSaved, { fileName: savedName }), 4500)
      }
    } catch (error) {
      setStatus(`${t.errorExportPrefix}: ${parseBackendError(error).message}`)
    } finally {
      setExporting(false)
    }
  }, [audio, exportFormat, exportMode, exporting, flashStatus, setStatus, t])

  const keyDownHandlerRef = useRef<(event: KeyboardEvent) => void>(() => undefined)
  keyDownHandlerRef.current = (event: KeyboardEvent) => {
    if (pendingAudio || confirmAction || showShortcuts) return
    const target = event.target as HTMLElement | null

    if ((event.ctrlKey || event.metaKey) && event.code === 'KeyO') {
      event.preventDefault()
      void handleOpenFile()
      return
    }
    if ((event.ctrlKey || event.metaKey) && event.code === 'KeyS') {
      if (!audio) return
      event.preventDefault()
      void handleExport()
      return
    }
    if (isTextEditableTarget(target) || !audio) return

    if (event.code === 'Space' && !event.ctrlKey && !event.metaKey && !event.altKey) {
      event.preventDefault()
      event.stopPropagation()
      if (!event.repeat) {
        void handleTogglePlay()
      }
      return
    }

    if (target?.tagName === 'SELECT') return

    if (event.code === 'KeyS' && !event.ctrlKey && !event.metaKey && !event.repeat) {
      event.preventDefault()
      void handleAuditionSeam()
    } else if (event.code === 'KeyM' && !event.ctrlKey && !event.metaKey && !event.repeat) {
      event.preventDefault()
      handleToggleMute()
    } else if (/^Digit[1-8]$/.test(event.code) && !event.ctrlKey && !event.metaKey) {
      const candidate = candidates[Number(event.code.slice(5)) - 1]
      if (candidate) {
        event.preventDefault()
        void handleSelectCandidate(candidate)
      }
    }
  }

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => keyDownHandlerRef.current(event)
    // Capture phase intercepts Space before a focused button consumes it.
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [])

  return (
    <div className={`app-shell ${isDragging ? 'is-dragging' : ''}`}>
      <TitleBar
        audio={audio}
        onOpenFile={() => void handleOpenFile()}
        onClearFile={() => setConfirmAction({ type: 'clear' })}
        onShowHelp={() => setShowShortcuts(true)}
        disabled={isLoadingFile}
      />

      {!audio ? (
        <main className="workspace workspace--empty">
          <EmptyDropzone
            isDragging={isDragging}
            isLoading={isLoadingFile}
            errorMessage={loadError}
            onOpenFile={() => void handleOpenFile()}
          />
        </main>
      ) : (
        <>
          <main className="workspace">
            <div className="workspace-main">
              <WaveformCanvas
                peaks={audio.peaks}
                duration={duration}
                start={start}
                end={end}
                crossfadeMs={effectiveCrossfadeMs}
                playheadRef={playheadRef}
                isPlaying={isPlaying && playbackMode === 'loop'}
                beatTimes={beatTimes}
                beatsPerBar={analysis?.beatsPerBar ?? null}
                downbeatOffset={analysis?.downbeatOffset ?? 0}
                regime={analysis?.regime ?? null}
                showBeats={showBeats}
                disabled={analyzing}
                onChangeBounds={updateBounds}
                onCommitBounds={handleBoundsCommit}
                onSeek={(timeSec) => void handleSeek(timeSec)}
                onToggleBeats={() => setShowBeats((prev) => !prev)}
              />

              <SeamInspector
                preview={seamPreview}
                seamMetrics={activeSeamMetrics}
                start={start}
                end={end}
                duration={duration}
                crossfadeMs={effectiveCrossfadeMs}
                curve={curve}
                disabled={analyzing}
                onChangeStart={handleChangeStart}
                onChangeEnd={handleChangeEnd}
                onSnapBoundary={(which) => void handleSnapBoundary(which)}
                onChangeCrossfade={handleChangeCrossfade}
                onChangeCurve={handleChangeCurve}
              />
            </div>

            <aside className="workspace-sidebar">
              <CandidateSidebar
                candidates={candidates}
                selectedId={selectedCandidateId}
                analyzing={analyzing}
                progress={progress}
                progressStage={progressStage}
                bpm={analysis?.bpm ?? null}
                beatsPerBar={analysis?.beatsPerBar ?? null}
                hasAudio={true}
                analysisMode={analysisMode}
                regime={analysis?.regime ?? null}
                meterConfidence={analysis?.meterConfidence ?? null}
                bpmConfidence={analysis?.bpmConfidence ?? null}
                onChangeAnalysisMode={handleChangeAnalysisMode}
                onAnalyze={() => void handleAnalyze()}
                onCancelAnalysis={() => void handleCancelAnalysis()}
                onSelectCandidate={(candidate) => void handleSelectCandidate(candidate)}
              />
            </aside>
          </main>

          <TransportBar
            isPlaying={isPlaying && playbackMode === 'loop'}
            audioAvailable={audioAvailable}
            audioError={audioError}
            playheadRef={playheadRef}
            loopOffsetRef={loopOffsetRef}
            start={start}
            end={end}
            loopDuration={loopDuration}
            volume={volume}
            muted={muted}
            exportMode={exportMode}
            exportFormat={exportFormat}
            exporting={exporting}
            disabled={analyzing}
            statusText={statusText}
            onTogglePlay={() => void handleTogglePlay()}
            onAuditionSeam={() => void handleAuditionSeam()}
            onSeek={(timeSec) => void handleSeek(timeSec)}
            onChangeVolume={handleChangeVolume}
            onToggleMute={handleToggleMute}
            onChangeExportMode={setExportMode}
            onChangeExportFormat={setExportFormat}
            onExport={() => void handleExport()}
          />
        </>
      )}

      {pendingAudio && (
        <TrimModal
          pending={pendingAudio}
          isPlaying={isPlaying && playbackMode === 'trim'}
          playheadRef={playheadRef}
          volume={volume}
          muted={muted}
          shortcutsDisabled={Boolean(confirmAction)}
          onChangeVolume={handleChangeVolume}
          onToggleMute={handleToggleMute}
          onPlayPreview={(s, e, from) => void handleTrimPlayPreview(s, e, from)}
          onPausePreview={() => void handleTrimPausePreview()}
          onSeekPreview={handleTrimSeekPreview}
          onCancel={() => void handleCancelTrim()}
          onConfirm={(s, e) => void handleConfirmTrim(s, e)}
        />
      )}

      {confirmAction && (
        <ConfirmDialog
          title={confirmAction.type === 'clear' ? t.confirmClearTitle : t.confirmReplaceTitle}
          description={
            confirmAction.type === 'clear'
              ? interpolate(t.confirmClearDesc, { fileName: audio?.fileName ?? '' })
              : interpolate(t.confirmReplaceDesc, {
                  fileName: audio?.fileName ?? pendingAudio?.fileName ?? '',
                })
          }
          detail={
            confirmAction.type === 'replace'
              ? interpolate(t.confirmReplaceDetail, { fileName: confirmAction.fileName })
              : undefined
          }
          confirmLabel={
            confirmAction.type === 'clear' ? t.confirmClearAction : t.confirmReplaceAction
          }
          danger={confirmAction.type === 'clear'}
          onCancel={() => setConfirmAction(null)}
          onConfirm={() => void handleConfirmAction()}
        />
      )}

      {showShortcuts && <ShortcutsDialog onClose={() => setShowShortcuts(false)} />}

      {isDragging && audio && (
        <div className="drop-overlay" aria-hidden="true">
          <div className="drop-overlay-card">{t.dropOverlayText}</div>
        </div>
      )}
    </div>
  )
}

export default App
