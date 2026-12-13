import { useCallback, useEffect, useRef, useState } from 'react'
import {
  analyzeLoops,
  applyTrim,
  cancelAnalysis,
  cancelTrim,
  clearAudio,
  exportLoop,
  isSupportedAudioPath,
  isVideoPath,
  loadAudio,
  onAnalysisProgress,
  onFileDrop,
  parseBackendError,
  pausePlayback,
  pickAudioFile,
  pickSaveWavPath,
  playLoop,
  snapToZeroCrossing,
} from './api/backend'
import type {
  AnalysisMode,
  CrossfadeCurve,
  ExportMode,
  LoopCandidate,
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
  DEFAULT_CROSSFADE_MS,
  MIN_CROSSFADE_MS,
  MIN_LOOP_GAP_SEC,
} from './lib/analysis'
import { clamp, defaultExportFileName } from './lib/format'
import { interpolate, useI18n } from './lib/i18n'
import { useLoopSession } from './lib/useLoopSession'
import { defaultAuditionPoint, usePlaybackTransport } from './lib/usePlaybackTransport'
import { useShortcuts } from './lib/useShortcuts'

type ConfirmAction =
  | { type: 'clear' }
  | { type: 'replace'; path: string; fileName: string }

function fileNameFromPath(path: string): string {
  const parts = path.split(/[\\/]/)
  return parts[parts.length - 1] || path
}

function App() {
  const { t } = useI18n()
  const tRef = useRef(t)
  tRef.current = t

  const [confirmAction, setConfirmAction] = useState<ConfirmAction | null>(null)
  const [isDragging, setIsDragging] = useState(false)
  const [showBeats, setShowBeats] = useState(true)
  const [showShortcuts, setShowShortcuts] = useState(false)

  const [exportMode, setExportMode] = useState<ExportMode>('loopOnly')
  const [exportFormat, setExportFormat] = useState<WavFormat>('pcm24')
  const [exporting, setExporting] = useState(false)
  const [statusText, setStatusText] = useState('')

  const statusTimerRef = useRef<number | null>(null)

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
  // bounds, so playback and export never use a render left stale by preview-only debounced syncs.
  const handleBoundsCommit = useCallback(
    (nextStart: number, nextEnd: number) => {
      if (!audio) return
      const s = clamp(nextStart, 0, Math.max(0, audio.duration - MIN_LOOP_GAP_SEC))
      const e = clamp(nextEnd, s + MIN_LOOP_GAP_SEC, audio.duration)
      const fadeMs = clamp(crossfadeMs, MIN_CROSSFADE_MS, computeMaxCrossfadeMs(s, e))
      void syncSeamNow(s, e, fadeMs, curve)
    },
    [audio, crossfadeMs, curve, syncSeamNow],
  )

  const reportPlaybackError = useCallback(
    (message: string) => {
      setStatus(`${t.errorPlaybackPrefix}: ${message}`)
    },
    [setStatus, t],
  )

  const reportAuditionError = useCallback(
    (message: string) => {
      flashStatus(`${t.errorAuditionPrefix}: ${message}`, 4500)
    },
    [flashStatus, t],
  )

  const reportTrimPreviewError = useCallback(
    (message: string) => {
      setStatus(`${t.errorAuditionPrefix}: ${message}`)
    },
    [setStatus, t],
  )

  const transport = usePlaybackTransport({
    start,
    end,
    curve,
    effectiveCrossfadeMs,
    loopDuration,
    hasAudio: audio !== null,
    isSeamRenderPending,
    syncSeamNow,
    reportPlaybackError,
    reportAuditionError,
    reportTrimPreviewError,
    onAuditionSuccess: () => setStatus(''),
  })

  const {
    isPlaying,
    playbackMode,
    audioAvailable,
    audioError,
    volume,
    muted,
    playheadRef,
    loopOffsetRef,
    applyPlaybackState,
    bumpSeekSeq,
    resetTransport,
    handleChangeVolume,
    handleToggleMute,
    handleTogglePlay,
    handleAuditionSeam,
    handleSeek,
    handleTrimSeekPreview,
    handleTrimPlayPreview,
    handleTrimPausePreview,
  } = transport

  const applyCandidate = useCallback(
    async (candidate: LoopCandidate) => {
      invalidateSeamSync()
      dispatch({ type: 'CANDIDATE_APPLIED', candidate })
      await syncSeamNow(candidate.start, candidate.end, candidate.crossfadeMs, candidate.curve)
      const auditionPoint = defaultAuditionPoint(candidate.start, candidate.end)
      bumpSeekSeq()
      playheadRef.current = auditionPoint
      loopOffsetRef.current = Math.max(0, auditionPoint - candidate.start)
      return auditionPoint
    },
    [bumpSeekSeq, dispatch, invalidateSeamSync, playheadRef, syncSeamNow],
  )

  useEffect(() => {
    return () => {
      clearStatusTimer()
    }
  }, [clearStatusTimer])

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
    }).catch(() => undefined)
    return () => {
      active = false
      unlisten?.()
    }
  }, [dispatch])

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
      resetTransport()
      dispatch({ type: 'FILE_LOAD_STARTED' })
      setStatus(isVideoPath(path) ? t.statusExtractingVideo : t.statusDecodingAudio)
      try {
        const summary = await loadAudio(path)
        bumpSeekSeq()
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
    [analyzing, bumpSeekSeq, dispatch, nextAnalysisRunId, playheadRef, resetTransport, setStatus, t],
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
    resetTransport()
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
    }).catch(() => undefined)
    return () => {
      active = false
      unlisten?.()
    }
  }, [])

  const handleCancelTrim = async () => {
    // Best-effort teardown when dismissing the trim modal.
    // Staging pending_audio preserves the active rendered_loop in SessionState, so cancelling
    // leaves the previous track immediately playable and exportable without re-rendering.
    resetTransport()
    await pausePlayback().catch(() => undefined)
    await cancelTrim().catch(() => undefined)
    dispatch({ type: 'TRIM_CANCELLED' })
    setStatus(audio ? t.statusTrimCancelled : t.statusReady)
  }

  const handleConfirmTrim = async (trimStart: number, trimEnd: number) => {
    // Best-effort pause of trim preview before applying the trim.
    resetTransport()
    await pausePlayback().catch(() => undefined)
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

  const isLoopPlaying = isPlaying && playbackMode === 'loop'

  const handleChangeStart = (nextStart: number) => {
    updateBounds(Math.min(nextStart, end - MIN_LOOP_GAP_SEC), end, isLoopPlaying)
  }

  const handleChangeEnd = (nextEnd: number) => {
    updateBounds(start, Math.max(nextEnd, start + MIN_LOOP_GAP_SEC), isLoopPlaying)
  }

  const handleSnapBoundary = async (which: 'start' | 'end') => {
    if (!audio) return
    try {
      const snapped = await snapToZeroCrossing(which === 'start' ? start : end, which === 'end')
      const nextStart = which === 'start' ? Math.min(snapped, end - MIN_LOOP_GAP_SEC) : start
      const nextEnd = which === 'end' ? Math.max(snapped, start + MIN_LOOP_GAP_SEC) : end
      const s = clamp(nextStart, 0, Math.max(0, audio.duration - MIN_LOOP_GAP_SEC))
      const e = clamp(nextEnd, s + MIN_LOOP_GAP_SEC, audio.duration)
      const nextFade = clamp(crossfadeMs, MIN_CROSSFADE_MS, computeMaxCrossfadeMs(s, e))
      dispatch({ type: 'BOUNDS_CHANGED', start: s, end: e, crossfadeMs: nextFade })
      void syncSeamNow(s, e, nextFade, curve)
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

  const handleCommitCrossfade = (ms: number) => {
    const clamped = clamp(ms, MIN_CROSSFADE_MS, maxCrossfadeMs)
    void syncSeamNow(start, end, clamped, curve)
  }

  const handleChangeCurve = (nextCurve: CrossfadeCurve) => {
    if (nextCurve === curve) return
    dispatch({ type: 'CURVE_CHANGED', curve: nextCurve })
    void syncSeamNow(start, end, effectiveCrossfadeMs, nextCurve)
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
      // Preview-only boundary/crossfade edits leave the committed render stale; flush before export.
      if (isSeamRenderPending()) {
        const synced = await syncSeamNow(start, end, effectiveCrossfadeMs, curve)
        if (!synced) return
      }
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
  }, [
    audio,
    curve,
    effectiveCrossfadeMs,
    end,
    exportFormat,
    exportMode,
    exporting,
    flashStatus,
    isSeamRenderPending,
    setStatus,
    start,
    syncSeamNow,
    t,
  ])

  useShortcuts({
    blocked: Boolean(pendingAudio) || confirmAction !== null || showShortcuts,
    hasAudio: audio !== null,
    candidates,
    openFile: () => void handleOpenFile(),
    exportLoop: () => void handleExport(),
    togglePlay: () => void handleTogglePlay(),
    auditionSeam: () => void handleAuditionSeam(),
    toggleMute: handleToggleMute,
    selectCandidate: (candidate) => void handleSelectCandidate(candidate),
    openHelp: () => setShowShortcuts(true),
  })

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
                onCommitCrossfade={handleCommitCrossfade}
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
