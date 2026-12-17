import type React from 'react'
import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from 'react'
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
import { computeMaxCrossfadeMs, DEFAULT_CROSSFADE_MS } from './analysis'
import { defaultExportFileName, type ExportNameKind } from './format'
import { interpolate, useI18n } from './i18n'
import type { PlayheadStore } from './playheadStore'
import { createRequestSeq } from './requestSeq'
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
  studioMode?: ExportNameKind
  start: number
  end: number
  effectiveCrossfadeMs: number
  curve: CrossfadeCurve
  dispatch: React.Dispatch<LoopSessionAction>
  playheadStore: PlayheadStore
  nextAnalysisRunId: () => number
  invalidateSeamSync: () => void
  invalidateSnapSeq: () => void
  isSeamRenderPending: () => boolean
  syncSeamNow: (
    nextStart: number,
    nextEnd: number,
    nextCrossfadeMs: number,
    nextCurve: CrossfadeCurve,
  ) => Promise<boolean>
  syncLoopNow?: (
    nextStart: number,
    nextEnd: number,
    nextCrossfadeMs: number,
    nextCurve: CrossfadeCurve,
  ) => Promise<boolean>
  bumpSeekSeq: () => void
  resetTransport: () => void
  onProjectCleared?: () => void
  onPrimaryTrackReplaced?: () => void
  onDropForSecondary?: (path: string) => boolean
  setStatus: (next: string | ((prev: string) => string)) => void
  flashStatus: (text: string, durationMs: number) => void
}

export function useProjectFiles({
  audio,
  pendingAudio,
  isLoadingFile,
  analyzing,
  studioMode = 'loop',
  start,
  end,
  effectiveCrossfadeMs,
  curve,
  dispatch,
  playheadStore,
  nextAnalysisRunId,
  invalidateSeamSync,
  invalidateSnapSeq,
  isSeamRenderPending,
  syncSeamNow,
  syncLoopNow,
  bumpSeekSeq,
  resetTransport,
  onProjectCleared,
  onPrimaryTrackReplaced,
  onDropForSecondary,
  setStatus,
  flashStatus,
}: UseProjectFilesParams) {
  const { t } = useI18n()

  const [confirmAction, setConfirmAction] = useState<ConfirmAction | null>(null)
  const [isDragging, setIsDragging] = useState(false)
  const [exportMode, setExportMode] = useState<ExportMode>('loopOnly')
  const [exportFormat, setExportFormat] = useState<WavFormat>('pcm24')
  const [exporting, setExporting] = useState(false)
  const [loadSeq] = useState(createRequestSeq)
  const isApplyingTrimRef = useRef(false)
  const openInFlightRef = useRef(false)
  const exportingRef = useRef(false)
  const latestLoopParamsRef = useRef({
    studioMode,
    start,
    end,
    effectiveCrossfadeMs,
    curve,
    exportFormat,
    exportMode,
    hasAudio: audio !== null,
  })
  useLayoutEffect(() => {
    latestLoopParamsRef.current = {
      studioMode,
      start,
      end,
      effectiveCrossfadeMs,
      curve,
      exportFormat,
      exportMode,
      hasAudio: audio !== null,
    }
  }, [audio, curve, effectiveCrossfadeMs, end, exportFormat, exportMode, start, studioMode])

  const runOpenPath = useCallback(
    async (path: string) => {
      if (!isSupportedAudioPath(path)) {
        dispatch({ type: 'LOAD_ERROR_SET', error: t.errorUnsupportedFormat })
        return
      }
      const reqId = loadSeq.next()
      // Best-effort cleanup of prior analysis, seam sync, and playback before opening a new file.
      if (analyzing) {
        nextAnalysisRunId()
        dispatch({ type: 'ANALYSIS_STOPPED' })
        await cancelAnalysis().catch(() => undefined)
      }
      invalidateSeamSync()
      invalidateSnapSeq()
      await pausePlayback().catch(() => undefined)
      if (!loadSeq.isCurrent(reqId)) return
      resetTransport()
      const loadingStatus = isVideoPath(path) ? t.statusExtractingVideo : t.statusDecodingAudio
      dispatch({ type: 'FILE_LOAD_STARTED' })
      setStatus(loadingStatus)
      try {
        const summary = await loadAudio(path)
        if (!loadSeq.isCurrent(reqId)) return
        bumpSeekSeq()
        playheadStore.set(0)
        dispatch({ type: 'FILE_LOAD_SUCCEEDED', summary })
        setStatus(interpolate(t.statusOpenedHint, { fileName: summary.fileName }))
      } catch (error) {
        if (!loadSeq.isCurrent(reqId)) return
        const parsed = parseBackendError(error)
        if (parsed.kind === 'cancelled') {
          dispatch({ type: 'FILE_LOAD_CANCELLED' })
          setStatus((prev) => (prev === loadingStatus ? '' : prev))
          return
        }
        const message = parsed.message || t.errorDecodeFailed
        dispatch({ type: 'FILE_LOAD_FAILED', error: message })
        setStatus(`${t.errorLoadPrefix}: ${message}`)
      }
    },
    [
      analyzing,
      bumpSeekSeq,
      dispatch,
      invalidateSeamSync,
      invalidateSnapSeq,
      loadSeq,
      nextAnalysisRunId,
      playheadStore,
      resetTransport,
      setStatus,
      t,
    ],
  )

  const openPath = useCallback(
    async (path: string) => {
      if (openInFlightRef.current) return
      openInFlightRef.current = true
      try {
        await runOpenPath(path)
      } finally {
        openInFlightRef.current = false
      }
    },
    [runOpenPath],
  )

  const handleOpenFile = useCallback(async () => {
    if (isLoadingFile || openInFlightRef.current) return
    openInFlightRef.current = true
    try {
      const path = await pickAudioFile({
        title: t.dialogOpenTitle,
        allMediaFilter: t.dialogFilterAllMedia,
        audioFilter: t.dialogFilterAudio,
        videoFilter: t.dialogFilterVideo,
      })
      if (path) await runOpenPath(path)
    } catch (error) {
      dispatch({
        type: 'LOAD_ERROR_SET',
        error: `${t.errorOpenDialogPrefix}: ${parseBackendError(error).message}`,
      })
    } finally {
      openInFlightRef.current = false
    }
  }, [dispatch, isLoadingFile, runOpenPath, t])

  const handleClearProject = async () => {
    loadSeq.invalidate()
    nextAnalysisRunId()
    invalidateSeamSync()
    invalidateSnapSeq()
    resetTransport()
    if (analyzing) {
      await cancelAnalysis().catch(() => undefined)
    }
    let clearError: string | null = null
    try {
      await clearAudio()
    } catch (error) {
      clearError = parseBackendError(error).message
    }
    playheadStore.set(0, 0)
    dispatch({ type: 'PROJECT_CLEARED' })
    onProjectCleared?.()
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

  const handleFileDrop = useEffectEvent((paths: string[]) => {
    setIsDragging(false)
    if (isLoadingFile || openInFlightRef.current) return
    const first = paths[0]
    if (!first) return
    if (!isSupportedAudioPath(first)) {
      const message = t.errorUnsupportedFormat
      if (!audio) dispatch({ type: 'LOAD_ERROR_SET', error: message })
      setStatus(message)
      return
    }
    if (audio && !pendingAudio && onDropForSecondary?.(first)) {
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
  })

  useEffect(() => {
    let active = true
    let unlisten: (() => void) | undefined
    void onFileDrop({
      onEnter: () => setIsDragging(true),
      onLeave: () => setIsDragging(false),
      onDrop: (paths) => handleFileDrop(paths),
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
  }, [])

  const handleCancelTrim = async () => {
    if (isApplyingTrimRef.current) return
    isApplyingTrimRef.current = true
    try {
      // Staging pending_audio preserves the active rendered_loop in Session, so cancelling
      // leaves the previous track immediately playable and exportable without re-rendering.
      resetTransport()
      await pausePlayback().catch(() => undefined)
      await cancelTrim().catch(() => undefined)
      dispatch({ type: 'TRIM_CANCELLED' })
      setStatus(audio ? t.statusTrimCancelled : t.statusReady)
    } finally {
      isApplyingTrimRef.current = false
    }
  }

  const handleConfirmTrim = async (trimStart: number, trimEnd: number) => {
    if (isApplyingTrimRef.current) return
    isApplyingTrimRef.current = true
    resetTransport()
    await pausePlayback().catch(() => undefined)
    try {
      const trimmed = await applyTrim(trimStart, trimEnd)
      invalidateSeamSync()
      invalidateSnapSeq()
      dispatch({ type: 'TRIM_APPLIED', audio: trimmed })
      onPrimaryTrackReplaced?.()
      playheadStore.set(0, 0)
      setStatus('')
      const initialCrossfadeMs = Math.min(
        DEFAULT_CROSSFADE_MS,
        computeMaxCrossfadeMs(0, trimmed.duration),
      )
      await (syncLoopNow ?? syncSeamNow)(0, trimmed.duration, initialCrossfadeMs, 'equalPower')
    } catch (error) {
      setStatus(`${t.errorTrimPrefix}: ${parseBackendError(error).message}`)
    } finally {
      isApplyingTrimRef.current = false
    }
  }

  const handleExport = useCallback(async () => {
    if (!audio || exporting || exportingRef.current) return
    exportingRef.current = true
    try {
      const outputPath = await pickSaveWavPath(
        defaultExportFileName(audio.fileName, latestLoopParamsRef.current.studioMode),
        {
          title: t.dialogSaveTitle,
          wavFilter: t.dialogFilterWav,
        },
      )
      if (!outputPath) {
        setStatus(t.statusExportCancelled)
        return
      }
      const live = latestLoopParamsRef.current
      if (!live.hasAudio) return
      setExporting(true)
      setStatus(t.statusExportWriting)
      // Preview-only boundary/crossfade edits leave the committed render stale; flush before export.
      if (isSeamRenderPending()) {
        const synced = await syncSeamNow(
          live.start,
          live.end,
          live.effectiveCrossfadeMs,
          live.curve,
        )
        if (!synced) {
          setStatus((prev) => (prev === t.statusExportWriting ? '' : prev))
          return
        }
      }
      const effectiveExportMode: ExportMode =
        live.studioMode === 'loop' ? live.exportMode : 'loopOnly'
      const result = await exportLoop(outputPath, live.exportFormat, effectiveExportMode)
      if (result.files.length > 1) {
        const names = result.files.map(fileNameFromPath).join(' + ')
        flashStatus(interpolate(t.statusExportSavedSplit, { files: names }), 5500)
      } else if (effectiveExportMode === 'taggedWav') {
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
      exportingRef.current = false
      setExporting(false)
    }
  }, [
    audio,
    exporting,
    flashStatus,
    isSeamRenderPending,
    setStatus,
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
