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
  AnalysisRegime,
  AudioSummary,
  CrossfadeCurve,
  ExportMode,
  LoopCandidate,
  PlaybackMode,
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
import { clamp, defaultExportFileName } from './lib/format'
import { interpolate, useI18n } from './lib/i18n'

type ConfirmAction =
  | { type: 'clear' }
  | { type: 'replace'; path: string; fileName: string }

function fileNameFromPath(path: string): string {
  const parts = path.split(/[\\/]/)
  return parts[parts.length - 1] || path
}

function isTextEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable) return true
  if (target.tagName === 'TEXTAREA') return true
  if (target.tagName === 'INPUT') {
    const type = (target as HTMLInputElement).type.toLowerCase()
    return !['range', 'button', 'checkbox', 'radio', 'submit', 'reset', 'file', 'color'].includes(type)
  }
  return false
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
  const [bpm, setBpm] = useState<number | null>(null)
  const [beatsPerBar, setBeatsPerBar] = useState<number | null>(null)
  const [beatTimes, setBeatTimes] = useState<number[]>([])
  const [downbeatOffset, setDownbeatOffset] = useState(0)
  const [regime, setRegime] = useState<AnalysisRegime | null>(null)
  const [meterConfidence, setMeterConfidence] = useState<number | null>(null)
  const [bpmConfidence, setBpmConfidence] = useState<number | null>(null)
  const [showBeats, setShowBeats] = useState(true)
  const [candidates, setCandidates] = useState<LoopCandidate[]>([])
  const [selectedCandidateId, setSelectedCandidateId] = useState<number | null>(null)

  const [isPlaying, setIsPlaying] = useState(false)
  const [playbackMode, setPlaybackMode] = useState<PlaybackMode>('idle')
  const [audioAvailable, setAudioAvailable] = useState(true)
  const [volume, setVolume] = useState<number>(() => {
    try {
      const saved = window.localStorage.getItem('seamforge.volume')
      const parsed = saved === null ? Number.NaN : Number(saved)
      return Number.isFinite(parsed) ? clamp(parsed, 0, 1) : 0.85
    } catch {
      return 0.85
    }
  })
  const [muted, setMuted] = useState(false)
  const [exportMode, setExportMode] = useState<ExportMode>('loopOnly')
  const [exportFormat, setExportFormat] = useState<WavFormat>('pcm24')
  const [exporting, setExporting] = useState(false)
  const [statusText, setStatusText] = useState('')
  const statusTimerRef = useRef<number | null>(null)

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

  const playheadRef = useRef(0)
  const loopOffsetRef = useRef(0)
  const analysisRunIdRef = useRef(0)
  const seamUpdateTimerRef = useRef<number | null>(null)
  const seamRequestIdRef = useRef(0)

  const duration = audio?.duration ?? 0
  const maxCrossfadeMs = computeMaxCrossfadeMs(start, end)
  const effectiveCrossfadeMs = clamp(crossfadeMs, 5, maxCrossfadeMs)
  const loopDuration = seamPreview?.loopDuration ?? Math.max(0, end - start - effectiveCrossfadeMs / 1000)
  const selectedCandidate = candidates.find((c) => c.id === selectedCandidateId) ?? null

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
          setStatusText(`${t.errorSeamRecalcPrefix}: ${String(error)}`)
        }
      }
    },
    [t],
  )

  const scheduleSeamSync = useCallback(
    (nextStart: number, nextEnd: number, nextFadeMs: number, nextCurve: CrossfadeCurve) => {
      if (seamUpdateTimerRef.current !== null) {
        window.clearTimeout(seamUpdateTimerRef.current)
      }
      seamUpdateTimerRef.current = window.setTimeout(() => {
        seamUpdateTimerRef.current = null
        void syncSeamNow(nextStart, nextEnd, nextFadeMs, nextCurve)
      }, 45)
    },
    [syncSeamNow],
  )

  useEffect(() => {
    return () => {
      if (seamUpdateTimerRef.current !== null) {
        window.clearTimeout(seamUpdateTimerRef.current)
      }
      if (statusTimerRef.current !== null) {
        window.clearTimeout(statusTimerRef.current)
      }
    }
  }, [])

  useEffect(() => {
    void setPlaybackVolume(muted ? 0 : volume).catch(() => undefined)
    try {
      window.localStorage.setItem('seamforge.volume', volume.toFixed(2))
    } catch {
      // Ignore storage errors
    }
  }, [muted, volume])

  const handleChangeVolume = useCallback((nextVolume: number) => {
    const clamped = clamp(nextVolume, 0, 1)
    setVolume(clamped)
    if (clamped > 0) setMuted(false)
  }, [])

  const handleToggleMute = useCallback(() => {
    setMuted((prev) => {
      if (prev && volume <= 0.001) setVolume(0.5)
      return !prev
    })
  }, [volume])

  // Subscribe to backend analysis progress events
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

  // Poll native audio playhead smoothly while playing (updates ref, never re-renders App at 60 FPS)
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
        if (!state.playing) {
          setIsPlaying(false)
          setPlaybackMode(state.mode)
          return
        }
      } catch {
        // Ignore transient poll errors during shutdown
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
        const message =
          typeof error === 'string'
            ? error
            : error instanceof Error
              ? error.message
              : t.errorDecodeFailed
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
      setLoadError(`${t.errorOpenDialogPrefix}: ${String(error)}`)
    }
  }, [isLoadingFile, openPath, t])

  const handleClearProject = useCallback(async () => {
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
    await clearAudio().catch(() => undefined)
    playheadRef.current = 0
    loopOffsetRef.current = 0
    setAudio(null)
    setPendingAudio(null)
    setSeamPreview(null)
    setStart(0)
    setEnd(0)
    setCrossfadeMs(40)
    setCurve('constantGain')
    setBpm(null)
    setBeatsPerBar(null)
    setBeatTimes([])
    setDownbeatOffset(0)
    setRegime(null)
    setMeterConfidence(null)
    setBpmConfidence(null)
    setCandidates([])
    setSelectedCandidateId(null)
    setLoadError(null)
    setStatusText(t.statusReady)
  }, [t])

  const handleConfirmAction = useCallback(async () => {
    const action = confirmAction
    if (!action) return
    setConfirmAction(null)
    if (action.type === 'clear') {
      await handleClearProject()
    } else {
      await openPath(action.path)
    }
  }, [confirmAction, handleClearProject, openPath])

  // Subscribe to native Tauri OS drag-and-drop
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

  const handleCancelTrim = useCallback(async () => {
    await pausePlayback().catch(() => undefined)
    await cancelTrim().catch(() => undefined)
    setIsPlaying(false)
    setPlaybackMode('idle')
    setPendingAudio(null)
    setStatusText(audio ? t.statusTrimCancelled : t.statusReady)
  }, [audio, t])

  const handleConfirmTrim = useCallback(
    async (trimStart: number, trimEnd: number) => {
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
        setCandidates([])
        setSelectedCandidateId(null)
        setBpm(null)
        setBeatsPerBar(null)
        setBeatTimes([])
        setDownbeatOffset(0)
        setRegime(null)
        setMeterConfidence(null)
        setBpmConfidence(null)
        playheadRef.current = 0
        loopOffsetRef.current = 0
        setStatusText('')
        await syncSeamNow(0, trimmed.duration, 40, 'constantGain')
      } catch (error) {
        setStatusText(`${t.errorTrimPrefix}: ${String(error)}`)
      }
    },
    [syncSeamNow, t],
  )

  const handleSelectCandidate = useCallback(
    async (candidate: LoopCandidate) => {
      setSelectedCandidateId(candidate.id)
      setStart(candidate.start)
      setEnd(candidate.end)
      setCrossfadeMs(candidate.crossfadeMs)
      setCurve(candidate.curve)
      await syncSeamNow(candidate.start, candidate.end, candidate.crossfadeMs, candidate.curve)
      const auditionPoint = Math.max(
        candidate.start,
        candidate.end - Math.min(2.5, (candidate.end - candidate.start) * 0.35),
      )
      playheadRef.current = auditionPoint
      loopOffsetRef.current = Math.max(0, auditionPoint - candidate.start)
      if (isPlaying) {
        const state = await playLoop(auditionPoint).catch(() => null)
        if (state) {
          setIsPlaying(state.playing)
          setPlaybackMode(state.mode)
          playheadRef.current = state.positionSec
          loopOffsetRef.current = state.loopOffsetSec
        }
      }
      setStatusText('')
    },
    [isPlaying, syncSeamNow],
  )

  const handleAnalyze = useCallback(async () => {
    if (!audio || analyzing) return
    const runId = ++analysisRunIdRef.current
    setAnalyzing(true)
    setProgress(0.02)
    setProgressStage(t.statusPreparingAnalysis)
    setStatusText(t.statusAnalyzingAudio)
    try {
      const result = await analyzeLoops({ mode: analysisMode })
      if (runId !== analysisRunIdRef.current) return
      setBpm(result.bpm)
      setBeatsPerBar(result.beatsPerBar)
      setBeatTimes(result.beatTimes)
      setDownbeatOffset(result.downbeatOffset ?? 0)
      setRegime(result.regime ?? null)
      setMeterConfidence(result.meterConfidence ?? null)
      setBpmConfidence(result.bpmConfidence ?? null)
      setCandidates(result.candidates)
      if (result.candidates.length > 0) {
        const best = result.candidates[0]
        setSelectedCandidateId(best.id)
        setStart(best.start)
        setEnd(best.end)
        setCrossfadeMs(best.crossfadeMs)
        setCurve(best.curve)
        await syncSeamNow(best.start, best.end, best.crossfadeMs, best.curve)
        playheadRef.current = Math.max(best.start, best.end - Math.min(2.5, (best.end - best.start) * 0.35))
        loopOffsetRef.current = Math.max(0, playheadRef.current - best.start)
        setStatusText('')
      } else {
        flashStatus(t.statusNoSeamsFound, 4000)
      }
    } catch (error) {
      if (runId === analysisRunIdRef.current) {
        const msg = String(error)
        if (msg.includes('отменён') || msg.toLowerCase().includes('cancel')) {
          setStatusText(t.statusAnalysisCancelled)
        } else {
          setStatusText(`${t.errorAnalysisPrefix}: ${msg}`)
        }
      }
    } finally {
      if (runId === analysisRunIdRef.current) {
        setAnalyzing(false)
        setProgress(0)
        setProgressStage('')
      }
    }
  }, [analysisMode, analyzing, audio, flashStatus, syncSeamNow, t])

  const handleCancelAnalysis = useCallback(async () => {
    analysisRunIdRef.current += 1
    setAnalyzing(false)
    setProgress(0)
    setProgressStage('')
    await cancelAnalysis().catch(() => undefined)
    setStatusText(t.statusAnalysisCancelled)
  }, [t])

  const handleChangeBounds = useCallback(
    (nextStart: number, nextEnd: number) => {
      if (!audio) return
      const s = clamp(nextStart, 0, Math.max(0, audio.duration - 0.1))
      const e = clamp(nextEnd, s + 0.1, audio.duration)
      const nextMaxFade = computeMaxCrossfadeMs(s, e)
      const nextFade = clamp(crossfadeMs, 5, nextMaxFade)
      setStart(s)
      setEnd(e)
      if (nextFade !== crossfadeMs) setCrossfadeMs(nextFade)
      setSelectedCandidateId(null)
      scheduleSeamSync(s, e, nextFade, curve)
    },
    [audio, crossfadeMs, curve, scheduleSeamSync],
  )

  const handleChangeStart = useCallback(
    (nextStart: number) => {
      handleChangeBounds(Math.min(nextStart, end - 0.1), end)
    },
    [end, handleChangeBounds],
  )

  const handleChangeEnd = useCallback(
    (nextEnd: number) => {
      handleChangeBounds(start, Math.max(nextEnd, start + 0.1))
    },
    [handleChangeBounds, start],
  )

  const handleSnapBoundary = useCallback(
    async (which: 'start' | 'end') => {
      if (!audio) return
      try {
        const snapped = await snapToZeroCrossing(which === 'start' ? start : end, which === 'end')
        if (which === 'start') handleChangeStart(snapped)
        else handleChangeEnd(snapped)
        flashStatus(t.statusSnappedZeroCrossing, 2200)
      } catch (error) {
        flashStatus(`${t.errorSnapPrefix}: ${String(error)}`, 4000)
      }
    },
    [audio, end, flashStatus, handleChangeEnd, handleChangeStart, start, t],
  )

  const handleChangeCrossfade = useCallback(
    (ms: number) => {
      const clamped = clamp(ms, 5, maxCrossfadeMs)
      setCrossfadeMs(clamped)
      setSelectedCandidateId(null)
      scheduleSeamSync(start, end, clamped, curve)
    },
    [curve, end, maxCrossfadeMs, scheduleSeamSync, start],
  )

  const handleChangeCurve = useCallback(
    (nextCurve: CrossfadeCurve) => {
      if (nextCurve === curve) return
      setCurve(nextCurve)
      setSelectedCandidateId(null)
      void syncSeamNow(start, end, effectiveCrossfadeMs, nextCurve)
    },
    [curve, effectiveCrossfadeMs, end, start, syncSeamNow],
  )

  const handleTogglePlay = useCallback(async () => {
    if (!audio) return
    try {
      if (isPlaying && playbackMode === 'loop') {
        const state = await pausePlayback()
        setIsPlaying(state.playing)
        setPlaybackMode(state.mode)
        setAudioAvailable(state.audioAvailable)
        playheadRef.current = state.positionSec
        loopOffsetRef.current = state.loopOffsetSec
      } else {
        const from =
          playheadRef.current >= start && playheadRef.current < end
            ? playheadRef.current
            : Math.max(start, end - Math.min(2.5, (end - start) * 0.35))
        const state = await playLoop(from)
        setIsPlaying(state.playing)
        setPlaybackMode(state.mode)
        setAudioAvailable(state.audioAvailable)
        playheadRef.current = state.positionSec
        loopOffsetRef.current = state.loopOffsetSec
      }
    } catch (error) {
      setStatusText(`${t.errorPlaybackPrefix}: ${String(error)}`)
    }
  }, [audio, end, isPlaying, playbackMode, start, t])

  const handleAuditionSeam = useCallback(async () => {
    if (!audio) return
    try {
      const state = await auditionSeam(2.5)
      setIsPlaying(state.playing)
      setPlaybackMode(state.mode)
      setAudioAvailable(state.audioAvailable)
      playheadRef.current = state.positionSec
      loopOffsetRef.current = state.loopOffsetSec
      setStatusText('')
    } catch (error) {
      flashStatus(`${t.errorAuditionPrefix}: ${String(error)}`, 4500)
    }
  }, [audio, flashStatus, t])

  const handleSeek = useCallback(
    async (timeSec: number) => {
      if (!audio) return
      const clamped = clamp(timeSec, start, end)
      playheadRef.current = clamped
      loopOffsetRef.current = clamp(clamped - start, 0, Math.max(0, loopDuration))
      if (isPlaying && playbackMode === 'loop') {
        try {
          const state = await seekPlayback(clamped)
          playheadRef.current = state.positionSec
          loopOffsetRef.current = state.loopOffsetSec
        } catch {
          // Ignore seek race
        }
      }
    },
    [audio, end, isPlaying, loopDuration, playbackMode, start],
  )

  const handleTrimPlayPreview = useCallback(
    async (trimStart: number, trimEnd: number, fromSec?: number) => {
      try {
        const state = await playTrimPreview(trimStart, trimEnd, fromSec ?? trimStart)
        setIsPlaying(state.playing)
        setPlaybackMode(state.mode)
        setAudioAvailable(state.audioAvailable)
        playheadRef.current = state.positionSec
      } catch (error) {
        setStatusText(`${t.errorAuditionPrefix}: ${String(error)}`)
      }
    },
    [t],
  )

  const handleTrimPausePreview = useCallback(async () => {
    try {
      const state = await pausePlayback()
      setIsPlaying(state.playing)
      setPlaybackMode(state.mode)
      playheadRef.current = state.positionSec
    } catch {
      setIsPlaying(false)
    }
  }, [])

  const handleExport = useCallback(async () => {
    if (!audio || exporting) return
    try {
      const suggested = defaultExportFileName(audio.fileName)
      const outputPath = await pickSaveWavPath(suggested, {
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
      setStatusText(`${t.errorExportPrefix}: ${String(error)}`)
    } finally {
      setExporting(false)
    }
  }, [audio, exportFormat, exportMode, exporting, flashStatus, t])

  // Global studio keyboard shortcuts when no modal is open
  useEffect(() => {
    if (pendingAudio || confirmAction) return
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null
      const isTextEditable = isTextEditableTarget(target)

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
      if (isTextEditable || !audio) return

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
        const index = Number(event.code.slice(5)) - 1
        const candidate = candidates[index]
        if (candidate) {
          event.preventDefault()
          void handleSelectCandidate(candidate)
        }
      }
    }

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
                beatsPerBar={beatsPerBar}
                downbeatOffset={downbeatOffset}
                regime={regime}
                showBeats={showBeats}
                disabled={analyzing}
                onChangeBounds={handleChangeBounds}
                onSeek={(t) => void handleSeek(t)}
                onToggleBeats={() => setShowBeats((prev) => !prev)}
              />

              <SeamInspector
                preview={seamPreview}
                seamMetrics={selectedCandidate?.seamMetrics ?? null}
                regime={regime}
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
                bpm={bpm}
                beatsPerBar={beatsPerBar}
                hasAudio={Boolean(audio)}
                analysisMode={analysisMode}
                regime={regime}
                meterConfidence={meterConfidence}
                bpmConfidence={bpmConfidence}
                onChangeAnalysisMode={setAnalysisMode}
                onAnalyze={() => void handleAnalyze()}
                onCancelAnalysis={() => void handleCancelAnalysis()}
                onSelectCandidate={(candidate) => void handleSelectCandidate(candidate)}
              />
            </aside>
          </main>

          <TransportBar
            isPlaying={isPlaying && playbackMode === 'loop'}
            audioAvailable={audioAvailable}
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
            onSeek={(t) => void handleSeek(t)}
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
          title={
            confirmAction.type === 'clear' ? t.confirmClearTitle : t.confirmReplaceTitle
          }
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
