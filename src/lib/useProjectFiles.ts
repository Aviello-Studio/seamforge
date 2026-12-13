import type React from 'react'
import { useCallback, useEffect, useRef, useState } from 'react'
import {
  applyTrim,
  cancelAnalysis,
  cancelTrim,
  clearAudio,
  exportLoop,
  isSupportedAudioPath,
  isVideoPath,
  loadAudio,
  onFileDrop,
  parseBackendError,
  pausePlayback,
  pickAudioFile,
  pickSaveWavPath,
} from '../api/backend'
import type { AudioSummary, CrossfadeCurve, ExportMode, WavFormat } from '../api/types'
import { DEFAULT_CROSSFADE_MS } from './analysis'
import { defaultExportFileName } from './format'
import { interpolate, useI18n } from './i18n'
import type { LoopSessionAction } from './useLoopSession'

export type ConfirmAction =
  | { type: 'clear' }
  | { type: 'replace'; path: string; fileName: string }

function fileNameFromPath(path: string): string {
  const parts = path.split(/[\\/]/)
  return parts[parts.length - 1] || path
}

export interface UseProjectFilesParams {
  audio: AudioSummary | null
  pendingAudio: AudioSummary | null
  isLoadingFile: boolean
  analyzing: boolean
  start: number
  end: number
  effectiveCrossfadeMs: number
  curve: CrossfadeCurve
  dispatch: React.Dispatch<LoopSessionAction>
  playheadRef: React.MutableRefObject<number>
  loopOffsetRef: React.MutableRefObject<number>
  nextAnalysisRunId: () => number
  invalidateSeamSync: () => void
  isSeamRenderPending: () => boolean
  syncSeamNow: (
    nextStart: number,
    nextEnd: number,
    nextCrossfadeMs: number,
    nextCurve: CrossfadeCurve,
  ) => Promise<boolean>
  bumpSeekSeq: () => void
  resetTransport: () => void
  setStatus: (text: string) => void
  flashStatus: (text: string, durationMs: number) => void
}

export function useProjectFiles({
  audio,
  pendingAudio,
  isLoadingFile,
  analyzing,
  start,
  end,
  effectiveCrossfadeMs,
  curve,
  dispatch,
  playheadRef,
  loopOffsetRef,
  nextAnalysisRunId,
  invalidateSeamSync,
  isSeamRenderPending,
  syncSeamNow,
  bumpSeekSeq,
  resetTransport,
  setStatus,
  flashStatus,
}: UseProjectFilesParams) {
  const { t } = useI18n()

  const [confirmAction, setConfirmAction] = useState<ConfirmAction | null>(null)
  const [isDragging, setIsDragging] = useState(false)
  const [exportMode, setExportMode] = useState<ExportMode>('loopOnly')
  const [exportFormat, setExportFormat] = useState<WavFormat>('pcm24')
  const [exporting, setExporting] = useState(false)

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

  return {
    confirmAction,
    setConfirmAction,
    isDragging,
    exportMode,
    setExportMode,
    exportFormat,
    setExportFormat,
    exporting,
    handleOpenFile,
    handleConfirmAction,
    handleCancelTrim,
    handleConfirmTrim,
    handleExport,
  }
}
