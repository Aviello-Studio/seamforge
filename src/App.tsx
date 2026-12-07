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
  updateLoopParams,
} from './api/backend'
import type {
  AnalysisMode,
  AnalysisResult,
  AudioSummary,
  CrossfadeCurve,
  ExportMode,
  LoopCandidate,
  PlaybackMode,
  PlaybackState,
  SeamPreviewData,
  WavFormat,
} from './api/types'
import { CandidateSidebar } from './components/CandidateSidebar'
import { ConfirmDialog } from './components/ConfirmDialog'
import { EmptyDropzone } from './components/EmptyDropzone'
import { SeamInspector } from './components/SeamInspector'
import { TitleBar } from './components/TitleBar'
import { TransportBar } from './components/TransportBar'
import { TrimModal } from './components/TrimModal'
import { WaveformCanvas } from './components/WaveformCanvas'
import { computeMaxCrossfadeMs } from './lib/analysis'
import { isTextEditableTarget } from './lib/dom'
import { clamp, defaultExportFileName } from './lib/format'
import { interpolate, useI18n } from './lib/i18n'

type ConfirmAction =
  | { type: 'clear' }
  | { type: 'replace'; path: string; fileName: string }

const EMPTY_CANDIDATES: LoopCandidate[] = []
const EMPTY_BEATS: number[] = []

function fileNameFromPath(path: string): string {
  const parts = path.split(/[\\/]/)
  return parts[parts.length - 1] || path
}

function defaultAuditionPoint(loopStart: number, loopEnd: number): number {
  return Math.max(loopStart, loopEnd - Math.min(2.5, (loopEnd - loopStart) * 0.35))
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

function App() {
  const { t } = useI18n()
  const [audio, setAudio] = useState<AudioSummary | null>(null)
  const [pendingAudio, setPendingAudio] = useState<AudioSummary | null>(null)
  const [confirmAction, setConfirmAction] = useState<ConfirmAction | null>(null)
  const [isDragging, setIsDragging] = useState(false)
  const [isLoadingFile, setIsLoadingFile] = useState(false)
  const [loadError, setLoadError] = useState<string | null>(null)

  const [start, setStart] = useState(0)
  const [end, setEnd] = useState(0)
  const [crossfadeMs, setCrossfadeMs] = useState(40)
  const [curve, setCurve] = useState<CrossfadeCurve>('constantGain')
  const [seamPreview, setSeamPreview] = useState<SeamPreviewData | null>(null)

  const [analyzing, setAnalyzing] = useState(false)
  const [analysisMode, setAnalysisMode] = useState<AnalysisMode>('auto')
  const [progress, setProgress] = useState(0)
  const [progressStage, setProgressStage] = useState('')
  const [analysis, setAnalysis] = useState<AnalysisResult | null>(null)
  const [showBeats, setShowBeats] = useState(true)
  const [selectedCandidateId, setSelectedCandidateId] = useState<number | null>(null)

  const [isPlaying, setIsPlaying] = useState(false)
  const [playbackMode, setPlaybackMode] = useState<PlaybackMode>('idle')
  const [audioAvailable, setAudioAvailable] = useState(true)
  const [audioError, setAudioError] = useState<string | null>(null)
  const [volume, setVolume] = useState<number>(readSavedVolume)
  const [muted, setMuted] = useState(false)
  const [exportMode, setExportMode] = useState<ExportMode>('loopOnly')
  const [exportFormat, setExportFormat] = useState<WavFormat>('pcm24')
  const [exporting, setExporting] = useState(false)
  const [statusText, setStatusText] = useState('')

  const statusTimerRef = useRef<number | null>(null)
  const playheadRef = useRef(0)
  const loopOffsetRef = useRef(0)
  const analysisRunIdRef = useRef(0)
  const seamUpdateTimerRef = useRef<number | null>(null)
  const seamRequestIdRef = useRef(0)

  const candidates = analysis?.candidates ?? EMPTY_CANDIDATES
  const beatTimes = analysis?.beatTimes ?? EMPTY_BEATS
  const duration = audio?.duration ?? 0
  const maxCrossfadeMs = computeMaxCrossfadeMs(start, end)
  const effectiveCrossfadeMs = clamp(crossfadeMs, 5, maxCrossfadeMs)
  const loopDuration = seamPreview?.loopDuration ?? Math.max(0, end - start - effectiveCrossfadeMs / 1000)
  const selectedCandidate = candidates.find((c) => c.id === selectedCandidateId) ?? null

  const applyPlaybackState = useCallback((state: PlaybackState) => {
    setIsPlaying(state.playing)
    setPlaybackMode(state.mode)
    setAudioAvailable(state.audioAvailable)
    setAudioError(state.audioError ?? null)
    playheadRef.current = state.positionSec
    loopOffsetRef.current = state.loopOffsetSec
  }, [])

  const flashStatus = useCallback((text: string, durationMs = 3500) => {
    if (statusTimerRef.current !== null) {
      window.clearTimeout(statusTimerRef.current)
      statusTimerRef.current = null
    }
    setStatusText(text)
    if (durationMs > 0) {
      statusTimerRef.current = window.setTimeout(() => {
        statusTimerRef.current = null
        setStatusText('')
      }, durationMs)
    }
  }, [])

  const syncSeamNow = useCallback(
    async (nextStart: number, nextEnd: number, nextFadeMs: number, nextCurve: CrossfadeCurve) => {
      if (!isTauriRuntime()) return
      const reqId = ++seamRequestIdRef.current
      try {
        const preview = await updateLoopParams(nextStart, nextEnd, nextFadeMs, nextCurve)
        if (reqId === seamRequestIdRef.current) {
          setSeamPreview(preview)
        }
      } catch (error) {
        if (reqId === seamRequestIdRef.current) {
          setStatusText(`${t.errorSeamRecalcPrefix}: ${parseBackendError(error).message}`)
        }
      }
    },
    [t],
  )

  const scheduleSeamSync = (
    nextStart: number,
    nextEnd: number,
    nextFadeMs: number,
    nextCurve: CrossfadeCurve,
  ) => {
    if (seamUpdateTimerRef.current !== null) {
      window.clearTimeout(seamUpdateTimerRef.current)
    }
    seamUpdateTimerRef.current = window.setTimeout(() => {
      seamUpdateTimerRef.current = null
      void syncSeamNow(nextStart, nextEnd, nextFadeMs, nextCurve)
    }, 45)
  }

  const applyCandidate = useCallback(
    async (candidate: LoopCandidate) => {
      setSelectedCandidateId(candidate.id)
      setStart(candidate.start)
      setEnd(candidate.end)
      setCrossfadeMs(candidate.crossfadeMs)
      setCurve(candidate.curve)
      await syncSeamNow(candidate.start, candidate.end, candidate.crossfadeMs, candidate.curve)
      const auditionPoint = defaultAuditionPoint(candidate.start, candidate.end)
      playheadRef.current = auditionPoint
      loopOffsetRef.current = Math.max(0, auditionPoint - candidate.start)
      return auditionPoint
    },
    [syncSeamNow],
  )

  useEffect(() => {
    return () => {
      if (seamUpdateTimerRef.current !== null) window.clearTimeout(seamUpdateTimerRef.current)
      if (statusTimerRef.current !== null) window.clearTimeout(statusTimerRef.current)
    }
  }, [])

  useEffect(() => {
    // Volume sync runs on mount and slider ticks; ignore backend errors when audio is unavailable.
    void setPlaybackVolume(muted ? 0 : volume).catch(() => undefined)
    try {
      window.localStorage.setItem('seamforge.volume', volume.toFixed(2))
    } catch {
      // Ignore storage quota or restricted-context failures.
    }
  }, [muted, volume])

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
      setProgress(payload.progress)
      setProgressStage(payload.stage)
    }).then((fn) => {
      if (!active) fn()
      else unlisten = fn
    })
    return () => {
      active = false
      unlisten?.()
    }
  }, [])

  // Poll playhead into refs so playback does not re-render App on every tick.
  useEffect(() => {
    if (!isPlaying || !isTauriRuntime()) return
    let stopped = false
    let timerId = 0

    const poll = async () => {
      if (stopped) return
      try {
        const state = await getPlaybackState()
        if (stopped) return
        playheadRef.current = state.positionSec
        loopOffsetRef.current = state.loopOffsetSec
        setAudioAvailable(state.audioAvailable)
        setAudioError(state.audioError ?? null)
        if (!state.playing) {
          setIsPlaying(false)
          setPlaybackMode(state.mode)
          return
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
        setLoadError(t.errorUnsupportedFormat)
        return
      }
      // Best-effort cleanup of prior analysis and playback before opening a new file.
      if (analyzing) {
        analysisRunIdRef.current += 1
        setAnalyzing(false)
        await cancelAnalysis().catch(() => undefined)
      }
      await pausePlayback().catch(() => undefined)
      setIsPlaying(false)
      setPlaybackMode('idle')
      setIsLoadingFile(true)
      setLoadError(null)
      setStatusText(isVideoPath(path) ? t.statusExtractingVideo : t.statusDecodingAudio)
      try {
        const summary = await loadAudio(path)
        playheadRef.current = 0
        setPendingAudio(summary)
        setStatusText(interpolate(t.statusOpenedHint, { fileName: summary.fileName }))
      } catch (error) {
        const parsed = parseBackendError(error)
        const message = parsed.message || t.errorDecodeFailed
        setLoadError(message)
        setStatusText(`${t.errorLoadPrefix}: ${message}`)
      } finally {
        setIsLoadingFile(false)
      }
    },
    [analyzing, t],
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
      setLoadError(`${t.errorOpenDialogPrefix}: ${parseBackendError(error).message}`)
    }
  }, [isLoadingFile, openPath, t])

  const handleClearProject = async () => {
    analysisRunIdRef.current += 1
    seamRequestIdRef.current += 1
    if (seamUpdateTimerRef.current !== null) {
      window.clearTimeout(seamUpdateTimerRef.current)
      seamUpdateTimerRef.current = null
    }
    setAnalyzing(false)
    setProgress(0)
    setProgressStage('')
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
    setAudio(null)
    setPendingAudio(null)
    setSeamPreview(null)
    setStart(0)
    setEnd(0)
    setCrossfadeMs(40)
    setCurve('constantGain')
    setAnalysis(null)
    setSelectedCandidateId(null)
    setLoadError(null)
    setStatusText(clearError || t.statusReady)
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

  useEffect(() => {
    let active = true
    let unlisten: (() => void) | undefined
    void onFileDrop({
      onEnter: () => setIsDragging(true),
      onLeave: () => setIsDragging(false),
      onDrop: (paths) => {
        setIsDragging(false)
        if (isLoadingFile) return
        const first = paths[0]
        if (!first) return
        if (!isSupportedAudioPath(first)) {
          const message = t.errorUnsupportedFormat
          if (!audio) setLoadError(message)
          setStatusText(message)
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
      },
    }).then((fn) => {
      if (!active) fn()
      else unlisten = fn
    })
    return () => {
      active = false
      unlisten?.()
    }
  }, [audio, isLoadingFile, openPath, pendingAudio, t])

  const handleCancelTrim = async () => {
    // Best-effort teardown when dismissing the trim modal.
    await pausePlayback().catch(() => undefined)
    await cancelTrim().catch(() => undefined)
    setIsPlaying(false)
    setPlaybackMode('idle')
    setPendingAudio(null)
    setStatusText(audio ? t.statusTrimCancelled : t.statusReady)
  }

  const handleConfirmTrim = async (trimStart: number, trimEnd: number) => {
    // Best-effort pause of trim preview before applying the trim.
    await pausePlayback().catch(() => undefined)
    setIsPlaying(false)
    setPlaybackMode('idle')
    try {
      const trimmed = await applyTrim(trimStart, trimEnd)
      setPendingAudio(null)
      setAudio(trimmed)
      setStart(0)
      setEnd(trimmed.duration)
      setCrossfadeMs(40)
      setCurve('constantGain')
      setAnalysis(null)
      setSelectedCandidateId(null)
      playheadRef.current = 0
      loopOffsetRef.current = 0
      setStatusText('')
      await syncSeamNow(0, trimmed.duration, 40, 'constantGain')
    } catch (error) {
      setStatusText(`${t.errorTrimPrefix}: ${parseBackendError(error).message}`)
    }
  }

  const handleSelectCandidate = useCallback(
    async (candidate: LoopCandidate) => {
      const auditionPoint = await applyCandidate(candidate)
      if (isPlaying) {
        try {
          const state = await playLoop(auditionPoint)
          applyPlaybackState(state)
          setStatusText('')
        } catch (error) {
          setStatusText(`${t.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
        }
      } else {
        setStatusText('')
      }
    },
    [applyCandidate, applyPlaybackState, isPlaying, t],
  )

  const handleAnalyze = async (modeOverride?: AnalysisMode) => {
    if (!audio || analyzing) return
    const effectiveMode = modeOverride ?? analysisMode
    const runId = ++analysisRunIdRef.current
    setAnalyzing(true)
    setProgress(0.02)
    setProgressStage(t.statusPreparingAnalysis)
    setStatusText(t.statusAnalyzingAudio)
    try {
      const result = await analyzeLoops({ mode: effectiveMode })
      if (runId !== analysisRunIdRef.current) return
      setAnalysis(result)
      if (result.candidates.length > 0) {
        await applyCandidate(result.candidates[0])
        setStatusText('')
      } else {
        flashStatus(t.statusNoSeamsFound, 4000)
      }
    } catch (error) {
      if (runId === analysisRunIdRef.current) {
        const parsed = parseBackendError(error)
        if (parsed.kind === 'cancelled') {
          setStatusText(t.statusAnalysisCancelled)
        } else {
          setStatusText(`${t.errorAnalysisPrefix}: ${parsed.message}`)
        }
      }
    } finally {
      if (runId === analysisRunIdRef.current) {
        setAnalyzing(false)
        setProgress(0)
        setProgressStage('')
      }
    }
  }

  const handleChangeAnalysisMode = (nextMode: AnalysisMode) => {
    if (nextMode === analysisMode) return
    setAnalysisMode(nextMode)
    if (audio && analysis !== null && !analyzing) {
      void handleAnalyze(nextMode)
    }
  }

  const handleCancelAnalysis = async () => {
    analysisRunIdRef.current += 1
    setAnalyzing(false)
    setProgress(0)
    setProgressStage('')
    try {
      await cancelAnalysis()
      setStatusText(t.statusAnalysisCancelled)
    } catch (error) {
      setStatusText(`${t.errorAnalysisPrefix}: ${parseBackendError(error).message}`)
    }
  }

  const handleChangeBounds = (nextStart: number, nextEnd: number) => {
    if (!audio) return
    const s = clamp(nextStart, 0, Math.max(0, audio.duration - 0.1))
    const e = clamp(nextEnd, s + 0.1, audio.duration)
    const nextFade = clamp(crossfadeMs, 5, computeMaxCrossfadeMs(s, e))
    setStart(s)
    setEnd(e)
    if (nextFade !== crossfadeMs) setCrossfadeMs(nextFade)
    setSelectedCandidateId(null)
    scheduleSeamSync(s, e, nextFade, curve)
  }

  const handleChangeStart = (nextStart: number) => {
    handleChangeBounds(Math.min(nextStart, end - 0.1), end)
  }

  const handleChangeEnd = (nextEnd: number) => {
    handleChangeBounds(start, Math.max(nextEnd, start + 0.1))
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
    const clamped = clamp(ms, 5, maxCrossfadeMs)
    setCrossfadeMs(clamped)
    setSelectedCandidateId(null)
    scheduleSeamSync(start, end, clamped, curve)
  }

  const handleChangeCurve = (nextCurve: CrossfadeCurve) => {
    if (nextCurve === curve) return
    setCurve(nextCurve)
    setSelectedCandidateId(null)
    void syncSeamNow(start, end, effectiveCrossfadeMs, nextCurve)
  }

  const handleTogglePlay = useCallback(async () => {
    if (!audio) return
    try {
      if (isPlaying && playbackMode === 'loop') {
        applyPlaybackState(await pausePlayback())
      } else {
        const from =
          playheadRef.current >= start && playheadRef.current < end
            ? playheadRef.current
            : defaultAuditionPoint(start, end)
        applyPlaybackState(await playLoop(from))
      }
    } catch (error) {
      setStatusText(`${t.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
    }
  }, [applyPlaybackState, audio, end, isPlaying, playbackMode, start, t])

  const handleAuditionSeam = useCallback(async () => {
    if (!audio) return
    try {
      applyPlaybackState(await auditionSeam(2.5))
      setStatusText('')
    } catch (error) {
      flashStatus(`${t.errorAuditionPrefix}: ${parseBackendError(error).message}`, 4500)
    }
  }, [applyPlaybackState, audio, flashStatus, t])

  const handleSeek = async (timeSec: number) => {
    if (!audio) return
    const clamped = clamp(timeSec, start, end)
    playheadRef.current = clamped
    loopOffsetRef.current = clamp(clamped - start, 0, Math.max(0, loopDuration))
    if (isPlaying && playbackMode === 'loop') {
      try {
        const state = await seekPlayback(clamped)
        playheadRef.current = state.positionSec
        loopOffsetRef.current = state.loopOffsetSec
      } catch (error) {
        setStatusText(`${t.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
      }
    }
  }

  const handleTrimPlayPreview = async (trimStart: number, trimEnd: number, fromSec?: number) => {
    try {
      applyPlaybackState(await playTrimPreview(trimStart, trimEnd, fromSec ?? trimStart))
    } catch (error) {
      setStatusText(`${t.errorAuditionPrefix}: ${parseBackendError(error).message}`)
    }
  }

  const handleTrimPausePreview = async () => {
    try {
      applyPlaybackState(await pausePlayback())
    } catch (error) {
      setIsPlaying(false)
      setStatusText(`${t.errorPlaybackPrefix}: ${parseBackendError(error).message}`)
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
        setStatusText(t.statusExportCancelled)
        return
      }
      setExporting(true)
      setStatusText(t.statusExportWriting)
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
      setStatusText(`${t.errorExportPrefix}: ${parseBackendError(error).message}`)
    } finally {
      setExporting(false)
    }
  }, [audio, exportFormat, exportMode, exporting, flashStatus, t])

  useEffect(() => {
    if (pendingAudio || confirmAction) return
    const onKeyDown = (event: KeyboardEvent) => {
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

    // Capture phase intercepts Space before a focused button consumes it.
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [
    audio,
    candidates,
    confirmAction,
    handleAuditionSeam,
    handleExport,
    handleOpenFile,
    handleSelectCandidate,
    handleToggleMute,
    handleTogglePlay,
    pendingAudio,
  ])

  return (
    <div className={`app-shell ${isDragging ? 'is-dragging' : ''}`}>
      <TitleBar
        audio={audio}
        onOpenFile={() => void handleOpenFile()}
        onClearFile={() => setConfirmAction({ type: 'clear' })}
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
                onChangeBounds={handleChangeBounds}
                onSeek={(timeSec) => void handleSeek(timeSec)}
                onToggleBeats={() => setShowBeats((prev) => !prev)}
              />

              <SeamInspector
                preview={seamPreview}
                seamMetrics={selectedCandidate?.seamMetrics ?? null}
                regime={analysis?.regime ?? null}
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
          onChangeVolume={handleChangeVolume}
          onToggleMute={handleToggleMute}
          onPlayPreview={(s, e, from) => void handleTrimPlayPreview(s, e, from)}
          onPausePreview={() => void handleTrimPausePreview()}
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

      {isDragging && audio && (
        <div className="drop-overlay" aria-hidden="true">
          <div className="drop-overlay-card">{t.dropOverlayText}</div>
        </div>
      )}
    </div>
  )
}

export default App
