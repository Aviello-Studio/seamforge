import { lazy, Suspense, useCallback, useLayoutEffect, useRef, useState } from 'react'
import { cancelAnalysis } from './api/backend'
import type { FullLoopStrategy, LoopScope } from './api/types'
import { ConfirmDialog } from './components/ConfirmDialog'
import { EmptyDropzone } from './components/EmptyDropzone'
import { StudioWorkspaces } from './components/StudioWorkspaces'
import { TitleBar } from './components/TitleBar'
import { TransportBar } from './components/TransportBar'
import { computeMaxCrossfadeMs, MIN_CROSSFADE_MS, MIN_LOOP_GAP_SEC } from './lib/analysis'
import { clamp } from './lib/format'
import { interpolate, useI18n } from './lib/i18n'
import { createPlayheadStore } from './lib/playheadStore'
import { useAnalysisController } from './lib/useAnalysisController'
import { useLoopSession } from './lib/useLoopSession'
import { type StudioMode, useMixStudio } from './lib/useMixStudio'
import { usePlaybackTransport } from './lib/usePlaybackTransport'
import { useProjectFiles } from './lib/useProjectFiles'
import { useShortcuts } from './lib/useShortcuts'
import { useStatusBanner } from './lib/useStatusBanner'

const LazyTrimModal = lazy(() =>
  import('./components/TrimModal').then((m) => ({ default: m.TrimModal })),
)
const LazyShortcutsDialog = lazy(() =>
  import('./components/ShortcutsDialog').then((m) => ({ default: m.ShortcutsDialog })),
)

function App() {
  const { t } = useI18n()
  const [showBeats, setShowBeats] = useState(true)
  const [showShortcuts, setShowShortcuts] = useState(false)
  const [exportMenuOpen, setExportMenuOpen] = useState(false)
  const [playheadStore] = useState(() => createPlayheadStore(0, 0))
  const { statusText, setStatus, flashStatus } = useStatusBanner()

  const transportBridgeRef = useRef({
    resetTransport: () => undefined as void,
    bumpSeekSeq: () => undefined as void,
    playLoopFrom: async (_fromSec: number) => false,
  })

  const onLoopCommittedRef = useRef<() => void>(() => undefined)
  const handleLoopCommitted = useCallback(() => onLoopCommittedRef.current(), [])

  const loop = useLoopSession({
    onLoopCommitted: handleLoopCommitted,
    setStatus,
    flashStatus,
  })
  const { session } = loop
  const { audio, pendingAudio, start, end, analyzing } = session

  const resyncLoopOnReturn = useCallback(
    () => loop.syncSeamNow(start, end, loop.effectiveCrossfadeMs, session.curve),
    [end, loop.effectiveCrossfadeMs, loop.syncSeamNow, session.curve, start],
  )
  const cancelLoopWork = useCallback(async (): Promise<boolean> => {
    const hadPending = loop.isSeamRenderPending()
    loop.invalidateSeamSync()
    if (analyzing) {
      loop.nextAnalysisRunId()
      loop.dispatch({ type: 'ANALYSIS_STOPPED' })
      await cancelAnalysis().catch(() => undefined)
    }
    return hadPending
  }, [
    analyzing,
    loop.dispatch,
    loop.invalidateSeamSync,
    loop.isSeamRenderPending,
    loop.nextAnalysisRunId,
  ])

  const handlePrimaryTrackSwapped = useCallback(
    (nextAudio: NonNullable<typeof audio>) => {
      loop.invalidateSeamSync()
      loop.invalidateSnapSeq()
      loop.resetFullLoopParams()
      loop.dispatch({ type: 'PRIMARY_TRACK_SWAPPED', audio: nextAudio })
    },
    [loop.dispatch, loop.invalidateSeamSync, loop.invalidateSnapSeq, loop.resetFullLoopParams],
  )

  const mix = useMixStudio({
    audio,
    playheadStore,
    resetTransport: useCallback(() => transportBridgeRef.current.resetTransport(), []),
    bumpSeekSeq: useCallback(() => transportBridgeRef.current.bumpSeekSeq(), []),
    playLoopFrom: useCallback((s: number) => transportBridgeRef.current.playLoopFrom(s), []),
    resyncLoopOnReturn,
    cancelLoopWork,
    onPrimaryTrackSwapped: handlePrimaryTrackSwapped,
    setStatus,
    flashStatus,
  })

  const isLoopMode = mix.studioMode === 'loop'
  const activeMixDuration =
    mix.studioMode === 'transition' ? (mix.transition.preview?.totalDurationSec ?? 0) : 0
  const activeTransportStart = isLoopMode ? start : 0
  const activeTransportEnd = isLoopMode ? end : activeMixDuration
  const activeTransportDuration = isLoopMode ? loop.loopDuration : activeMixDuration

  const isActiveRenderPending = useCallback(() => {
    if (mix.studioMode === 'loop') return loop.isSeamRenderPending()
    return false
  }, [loop.isSeamRenderPending, mix.studioMode])

  const syncActiveRenderNow = useCallback(
    async (s: number, e: number, fadeMs: number, curve: typeof session.curve) => {
      if (mix.studioMode === 'loop') return loop.syncSeamNow(s, e, fadeMs, curve)
      return true
    },
    [loop.syncSeamNow, mix.studioMode],
  )

  const transport = usePlaybackTransport({
    playheadStore,
    start: activeTransportStart,
    end: activeTransportEnd,
    curve: session.curve,
    effectiveCrossfadeMs: loop.effectiveCrossfadeMs,
    loopDuration: activeTransportDuration,
    hasAudio: audio !== null,
    isSeamRenderPending: isActiveRenderPending,
    syncSeamNow: syncActiveRenderNow,
    setStatus,
    flashStatus,
  })

  useLayoutEffect(() => {
    onLoopCommittedRef.current = mix.markLoopCommitted
    transportBridgeRef.current = {
      resetTransport: transport.resetTransport,
      bumpSeekSeq: transport.bumpSeekSeq,
      playLoopFrom: transport.playLoopFrom,
    }
  }, [
    mix.markLoopCommitted,
    transport.bumpSeekSeq,
    transport.playLoopFrom,
    transport.resetTransport,
  ])

  const handleDropForSecondary = useCallback(
    (path: string): boolean => {
      if (mix.studioMode !== 'loop' && !mix.secondaryAudio) {
        void mix.loadTrackBFromPath(path)
        return true
      }
      return false
    },
    [mix.loadTrackBFromPath, mix.secondaryAudio, mix.studioMode],
  )

  const handleProjectCleared = useCallback(() => {
    loop.resetFullLoopOnClear()
    mix.handleResetOnProjectClear()
  }, [loop.resetFullLoopOnClear, mix.handleResetOnProjectClear])

  const handlePrimaryTrackReplaced = useCallback(() => {
    loop.resetFullLoopParams()
    mix.handleResetOnPrimaryTrackReplaced()
  }, [loop.resetFullLoopParams, mix.handleResetOnPrimaryTrackReplaced])

  const files = useProjectFiles({
    audio,
    pendingAudio,
    isLoadingFile: session.isLoadingFile,
    analyzing,
    studioMode: mix.studioMode,
    start: activeTransportStart,
    end: activeTransportEnd,
    effectiveCrossfadeMs: loop.effectiveCrossfadeMs,
    curve: session.curve,
    dispatch: loop.dispatch,
    playheadStore,
    nextAnalysisRunId: loop.nextAnalysisRunId,
    invalidateSeamSync: loop.invalidateSeamSync,
    invalidateSnapSeq: loop.invalidateSnapSeq,
    isSeamRenderPending: isActiveRenderPending,
    syncSeamNow: syncActiveRenderNow,
    syncLoopNow: loop.syncSeamNow,
    bumpSeekSeq: transport.bumpSeekSeq,
    resetTransport: transport.resetTransport,
    onProjectCleared: handleProjectCleared,
    onPrimaryTrackReplaced: handlePrimaryTrackReplaced,
    onDropForSecondary: handleDropForSecondary,
    setStatus,
    flashStatus,
  })

  const analysisCtrl = useAnalysisController({
    audio,
    analyzing,
    analysisMode: session.analysisMode,
    hasAnalysis: session.analysis !== null,
    loopScope: loop.loopScope,
    fullLoopStrategy: loop.fullLoopStrategy,
    fullLoopMicroStretch: loop.fullLoopMicroStretch,
    onFullLoopAnalyzed: loop.applyFullLoopAnalysis,
    dispatch: loop.dispatch,
    playheadStore,
    nextAnalysisRunId: loop.nextAnalysisRunId,
    isCurrentAnalysisRun: loop.isCurrentAnalysisRun,
    invalidateSeamSync: loop.invalidateSeamSync,
    invalidateSnapSeq: loop.invalidateSnapSeq,
    syncSeamNow: loop.syncSeamNow,
    bumpSeekSeq: transport.bumpSeekSeq,
    isPlayingNow: transport.isPlayingNow,
    playLoopFrom: transport.playLoopFrom,
    setStatus,
    flashStatus,
  })

  const isLoopPlaying = transport.isPlaying && transport.playbackMode === 'loop'
  const boundsSyncMode = isLoopPlaying ? 'commit' : 'preview'
  const handleClearFile = useCallback(() => files.setConfirmAction({ type: 'clear' }), [files.setConfirmAction])
  const handleShowHelp = useCallback(() => setShowShortcuts(true), [])
  const handleCloseHelp = useCallback(() => setShowShortcuts(false), [])
  const handleToggleBeats = useCallback(() => setShowBeats((prev) => !prev), [])
  const handleChangeStudioMode = useCallback(
    (nextMode: StudioMode) => {
      void mix.setStudioMode(nextMode)
    },
    [mix.setStudioMode],
  )
  const handleOpenTrackA = useCallback(() => {
    void files.handleOpenFile()
  }, [files.handleOpenFile])
  const handleChangeStart = useCallback(
    (nextStart: number) => loop.updateBounds(Math.min(nextStart, end - MIN_LOOP_GAP_SEC), end, boundsSyncMode),
    [boundsSyncMode, end, loop.updateBounds],
  )
  const handleChangeEnd = useCallback(
    (nextEnd: number) => loop.updateBounds(start, Math.max(nextEnd, start + MIN_LOOP_GAP_SEC), boundsSyncMode),
    [boundsSyncMode, loop.updateBounds, start],
  )
  const handleAnalyzeClick = useCallback(() => void analysisCtrl.handleAnalyze(), [analysisCtrl.handleAnalyze])

  const resyncFullLoop = useCallback(
    (clearAnalysis = false, overrideCrossfadeMs?: number) => {
      if (clearAnalysis) loop.dispatch({ type: 'ANALYSIS_CLEARED' })
      if (audio) {
        void loop.syncSeamNow(
          start,
          end,
          overrideCrossfadeMs ?? loop.effectiveCrossfadeMs,
          session.curve,
        )
      }
    },
    [audio, end, loop.dispatch, loop.effectiveCrossfadeMs, loop.syncSeamNow, session.curve, start],
  )

  const handleChangeLoopScope = useCallback(
    (nextScope: LoopScope) => {
      if (nextScope === loop.loopScope) return
      const nextIsFullTrack = nextScope === 'fullTrack'
      const nextFade = clamp(
        session.crossfadeMs,
        MIN_CROSSFADE_MS,
        computeMaxCrossfadeMs(start, end, nextIsFullTrack),
      )
      loop.setLoopScope(nextScope)
      if (nextFade !== session.crossfadeMs) {
        loop.dispatch({ type: 'CROSSFADE_CHANGED', crossfadeMs: nextFade })
      }
      if (audio && session.analysis !== null && !analyzing) {
        loop.dispatch({ type: 'ANALYSIS_CLEARED' })
        loop.markSeamRenderPending()
        void analysisCtrl.handleAnalyze(undefined, nextScope)
      } else {
        resyncFullLoop(true, nextFade)
      }
    },
    [
      analysisCtrl.handleAnalyze,
      analyzing,
      audio,
      end,
      loop.dispatch,
      loop.loopScope,
      loop.markSeamRenderPending,
      loop.setLoopScope,
      resyncFullLoop,
      session.analysis,
      session.crossfadeMs,
      start,
    ],
  )
  const handleChangeFullLoopStrategy = useCallback(
    (strategy: FullLoopStrategy) => {
      if (strategy === loop.fullLoopStrategy) return
      loop.setFullLoopStrategy(strategy)
      if (loop.loopScope === 'fullTrack') {
        if (audio && session.analysis !== null && !analyzing) {
          loop.dispatch({ type: 'ANALYSIS_CLEARED' })
          loop.markSeamRenderPending()
          void analysisCtrl.handleAnalyze(undefined, 'fullTrack', strategy)
        } else {
          resyncFullLoop()
        }
      }
    },
    [
      analysisCtrl.handleAnalyze,
      analyzing,
      audio,
      loop.dispatch,
      loop.fullLoopStrategy,
      loop.loopScope,
      loop.markSeamRenderPending,
      loop.setFullLoopStrategy,
      resyncFullLoop,
      session.analysis,
    ],
  )
  const handleChangeFullLoopMicroStretch = useCallback(
    (enabled: boolean) => {
      loop.setFullLoopMicroStretch(enabled)
      if (loop.loopScope === 'fullTrack') {
        resyncFullLoop()
      }
    },
    [loop.loopScope, loop.setFullLoopMicroStretch, resyncFullLoop],
  )

  const handleSelectCandidateByIndex = useCallback(
    (idx: number): boolean => {
      if (mix.studioMode === 'loop') {
        const c = loop.candidates[idx]
        if (!c) return false
        void analysisCtrl.handleSelectCandidate(c)
        return true
      }
      const c = mix.transition.analysis?.candidates[idx]
      if (!c) return false
      void mix.transition.selectCandidate(c)
      return true
    },
    [analysisCtrl.handleSelectCandidate, loop.candidates, mix.studioMode, mix.transition],
  )

  const transportDisabled =
    mix.studioMode === 'loop'
      ? analyzing
      : mix.transition.analyzing || mix.transition.rendering || !mix.transition.preview

  const handleAuditionActive = useCallback(() => {
    if (transportDisabled || !transport.audioAvailable) return
    if (mix.studioMode === 'loop') void transport.handleAuditionSeam()
    else if (mix.studioMode === 'transition') void mix.transition.testTransition()
  }, [
    mix.studioMode,
    mix.transition.testTransition,
    transport.audioAvailable,
    transport.handleAuditionSeam,
    transportDisabled,
  ])

  const shortcutsBlocked =
    Boolean(pendingAudio) || files.confirmAction !== null || showShortcuts || exportMenuOpen

  useShortcuts({
    blocked: shortcutsBlocked,
    hasAudio: audio !== null,
    openFile: files.handleOpenFile,
    exportLoop: useCallback(() => { if (!transportDisabled) void files.handleExport() }, [files.handleExport, transportDisabled]),
    togglePlay: useCallback(() => { if (!transportDisabled) void transport.handleTogglePlay() }, [transport.handleTogglePlay, transportDisabled]),
    auditionSeam: handleAuditionActive,
    toggleMute: transport.handleToggleMute,
    selectCandidateByIndex: handleSelectCandidateByIndex,
    openHelp: handleShowHelp,
  })

  return (
    <div className={`app-shell ${files.isDragging ? 'is-dragging' : ''}`}>
      <TitleBar
        audio={audio}
        studioMode={mix.studioMode}
        onChangeStudioMode={handleChangeStudioMode}
        onOpenFile={files.handleOpenFile}
        onClearFile={handleClearFile}
        onShowHelp={handleShowHelp}
        disabled={session.isLoadingFile}
      />

      {!audio ? (
        <main className="workspace workspace--empty">
          <EmptyDropzone
            isDragging={files.isDragging}
            isLoading={session.isLoadingFile}
            errorMessage={session.loadError}
            onOpenFile={files.handleOpenFile}
          />
        </main>
      ) : (
        <>
          <StudioWorkspaces
            audio={audio}
            loop={loop}
            mix={mix}
            transport={transport}
            analysisCtrl={analysisCtrl}
            showBeats={showBeats}
            shortcutsBlocked={shortcutsBlocked}
            onToggleBeats={handleToggleBeats}
            onChangeStart={handleChangeStart}
            onChangeEnd={handleChangeEnd}
            onAnalyzeClick={handleAnalyzeClick}
            onChangeLoopScope={handleChangeLoopScope}
            onChangeFullLoopStrategy={handleChangeFullLoopStrategy}
            onChangeFullLoopMicroStretch={handleChangeFullLoopMicroStretch}
            onOpenTrackA={handleOpenTrackA}
          />

          <TransportBar
            isPlaying={isLoopPlaying}
            audioAvailable={transport.audioAvailable}
            audioError={transport.audioError}
            playheadStore={playheadStore}
            start={activeTransportStart}
            end={activeTransportEnd}
            loopDuration={activeTransportDuration}
            volume={transport.volume}
            muted={transport.muted}
            exportMode={files.exportMode}
            exportFormat={files.exportFormat}
            exporting={files.exporting}
            disabled={transportDisabled}
            statusText={statusText}
            auditionLabel={mix.studioMode === 'transition' ? t.transportTestTransition : t.transportSeam}
            auditionTitle={mix.studioMode === 'transition' ? t.transportTestTransitionTitle : t.transportSeamTitle}
            showAuditionButton={true}
            onTogglePlay={transport.handleTogglePlay}
            onAuditionSeam={handleAuditionActive}
            onSeek={transport.handleSeek}
            onChangeVolume={transport.handleChangeVolume}
            onToggleMute={transport.handleToggleMute}
            onChangeExportMode={files.setExportMode}
            onChangeExportFormat={files.setExportFormat}
            onExport={files.handleExport}
            onExportMenuOpenChange={setExportMenuOpen}
          />
        </>
      )}

      {pendingAudio && (
        <Suspense fallback={null}>
          <LazyTrimModal
            pending={pendingAudio}
            isPlaying={transport.isPlaying && transport.playbackMode === 'trim'}
            playheadStore={playheadStore}
            volume={transport.volume}
            muted={transport.muted}
            shortcutsDisabled={Boolean(files.confirmAction)}
            onChangeVolume={transport.handleChangeVolume}
            onToggleMute={transport.handleToggleMute}
            onPlayPreview={(s, e, from) => void transport.handleTrimPlayPreview(s, e, from)}
            onPausePreview={() => void transport.handleTrimPausePreview()}
            onSeekPreview={transport.handleTrimSeekPreview}
            onCancel={() => void files.handleCancelTrim()}
            onConfirm={(s, e) => void files.handleConfirmTrim(s, e)}
          />
        </Suspense>
      )}

      {files.confirmAction && (
        <ConfirmDialog
          title={files.confirmAction.type === 'clear' ? t.confirmClearTitle : t.confirmReplaceTitle}
          description={
            files.confirmAction.type === 'clear'
              ? interpolate(t.confirmClearDesc, { fileName: audio?.fileName ?? '' })
              : interpolate(t.confirmReplaceDesc, { fileName: audio?.fileName ?? pendingAudio?.fileName ?? '' })
          }
          detail={
            files.confirmAction.type === 'replace'
              ? interpolate(t.confirmReplaceDetail, { fileName: files.confirmAction.fileName })
              : undefined
          }
          confirmLabel={files.confirmAction.type === 'clear' ? t.confirmClearAction : t.confirmReplaceAction}
          danger={files.confirmAction.type === 'clear'}
          onCancel={() => files.setConfirmAction(null)}
          onConfirm={() => void files.handleConfirmAction()}
        />
      )}

      {showShortcuts && (
        <Suspense fallback={null}>
          <LazyShortcutsDialog onClose={handleCloseHelp} />
        </Suspense>
      )}

      {files.isDragging && audio && (
        <div className="drop-overlay" aria-hidden="true">
          <div className="drop-overlay-card">{t.dropOverlayText}</div>
        </div>
      )}
    </div>
  )
}

export default App
