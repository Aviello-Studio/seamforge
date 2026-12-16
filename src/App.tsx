import { useCallback, useRef, useState } from 'react'
import { cancelAnalysis } from './api/backend'
import type { FullLoopStrategy, FullTrackLoopResult, LoopScope } from './api/types'
import { CandidateSidebar } from './components/CandidateSidebar'
import { ConfirmDialog } from './components/ConfirmDialog'
import { EmptyDropzone } from './components/EmptyDropzone'
import { MashupWorkspace } from './components/MashupWorkspace'
import { SeamInspector } from './components/SeamInspector'
import { ShortcutsDialog } from './components/ShortcutsDialog'
import { TitleBar } from './components/TitleBar'
import { TransitionWorkspace } from './components/TransitionWorkspace'
import { TransportBar } from './components/TransportBar'
import { TrimModal } from './components/TrimModal'
import { WaveformCanvas } from './components/WaveformCanvas'
import { MIN_LOOP_GAP_SEC } from './lib/analysis'
import { interpolate, useI18n } from './lib/i18n'
import { useAnalysisController } from './lib/useAnalysisController'
import { type FullLoopRenderConfig, useLoopSession } from './lib/useLoopSession'
import { useMixStudio } from './lib/useMixStudio'
import { usePlaybackTransport } from './lib/usePlaybackTransport'
import { useProjectFiles } from './lib/useProjectFiles'
import { useShortcuts } from './lib/useShortcuts'
import { useStatusBanner } from './lib/useStatusBanner'

function App() {
  const { t } = useI18n()
  const [showBeats, setShowBeats] = useState(true)
  const [showShortcuts, setShowShortcuts] = useState(false)
  const [exportMenuOpen, setExportMenuOpen] = useState(false)
  const { statusText, setStatus, flashStatus } = useStatusBanner()

  const fullLoopRef = useRef<FullLoopRenderConfig>({
    active: false,
    strategy: 'edgeWrap',
    tailMs: 250,
    microStretchRatio: 1.0,
  })
  const transportBridgeRef = useRef({
    setPlayhead: (_pos: number, _offset?: number) => undefined as void,
    resetTransport: () => undefined as void,
    bumpSeekSeq: () => undefined as void,
    playLoopFrom: async (_fromSec: number) => false,
  })

  const onLoopCommittedRef = useRef<() => void>(() => undefined)
  const handleLoopCommitted = useCallback(() => onLoopCommittedRef.current(), [])

  const loop = useLoopSession({
    fullLoopRef,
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
  const bridgePlayheadStore = useRef({
    get: () => ({ positionSec: 0, loopOffsetSec: 0 }),
    set: (pos: number, offset?: number) => transportBridgeRef.current.setPlayhead(pos, offset),
    subscribe: () => () => undefined,
  }).current

  const mix = useMixStudio({
    audio,
    playheadStore: bridgePlayheadStore,
    resetTransport: useCallback(() => transportBridgeRef.current.resetTransport(), []),
    bumpSeekSeq: useCallback(() => transportBridgeRef.current.bumpSeekSeq(), []),
    playLoopFrom: useCallback((s: number) => transportBridgeRef.current.playLoopFrom(s), []),
    resyncLoopOnReturn,
    cancelLoopWork,
    setStatus,
    flashStatus,
  })

  onLoopCommittedRef.current = mix.markLoopCommitted

  fullLoopRef.current = {
    active: mix.loopScope === 'fullTrack',
    strategy: mix.fullLoopStrategy,
    tailMs: mix.fullLoopTailMs,
    microStretchRatio: mix.fullLoopMicroStretch ? mix.fullLoopMicroStretchRatio : 1.0,
  }

  const isLoopMode = mix.studioMode === 'loop'
  const activeMixDuration =
    mix.studioMode === 'transition'
      ? (mix.transition.preview?.totalDurationSec ?? 0)
      : mix.studioMode === 'mashup'
        ? (mix.mashup.preview?.totalDurationSec ?? 0)
        : 0
  const activeTransportStart = isLoopMode ? start : 0
  const activeTransportEnd = isLoopMode ? end : activeMixDuration
  const activeTransportDuration = isLoopMode ? loop.loopDuration : activeMixDuration

  const isActiveRenderPending = useCallback(() => {
    if (mix.studioMode === 'loop') return loop.isSeamRenderPending()
    if (mix.studioMode === 'mashup') return mix.mashup.isPending()
    return false
  }, [loop.isSeamRenderPending, mix.mashup.isPending, mix.studioMode])

  const syncActiveRenderNow = useCallback(
    async (s: number, e: number, fadeMs: number, curve: typeof session.curve) => {
      if (mix.studioMode === 'loop') return loop.syncSeamNow(s, e, fadeMs, curve)
      if (mix.studioMode === 'mashup') return mix.mashup.flushNow()
      return true
    },
    [loop.syncSeamNow, mix.mashup.flushNow, mix.studioMode],
  )

  const transport = usePlaybackTransport({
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

  transportBridgeRef.current = {
    setPlayhead: transport.playheadStore.set,
    resetTransport: transport.resetTransport,
    bumpSeekSeq: transport.bumpSeekSeq,
    playLoopFrom: transport.playLoopFrom,
  }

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
    playheadStore: transport.playheadStore,
    nextAnalysisRunId: loop.nextAnalysisRunId,
    invalidateSeamSync: loop.invalidateSeamSync,
    invalidateSnapSeq: loop.invalidateSnapSeq,
    isSeamRenderPending: isActiveRenderPending,
    syncSeamNow: syncActiveRenderNow,
    syncLoopNow: loop.syncSeamNow,
    bumpSeekSeq: transport.bumpSeekSeq,
    resetTransport: transport.resetTransport,
    onProjectCleared: mix.handleResetOnProjectClear,
    onPrimaryTrackReplaced: mix.handleResetOnPrimaryTrackReplaced,
    onDropForSecondary: handleDropForSecondary,
    setStatus,
    flashStatus,
  })

  const handleFullLoopAnalyzed = useCallback(
    (fullResult: FullTrackLoopResult) => {
      mix.setFullLoopTailMs(fullResult.recommendedTailMs)
      mix.setFullLoopMicroStretchRatio(fullResult.recommendedMicroStretch)
      fullLoopRef.current = {
        active: true,
        strategy: mix.fullLoopStrategy,
        tailMs: fullResult.recommendedTailMs,
        microStretchRatio: mix.fullLoopMicroStretch ? fullResult.recommendedMicroStretch : 1.0,
      }
    },
    [mix.fullLoopMicroStretch, mix.fullLoopStrategy, mix.setFullLoopMicroStretchRatio, mix.setFullLoopTailMs],
  )

  const analysisCtrl = useAnalysisController({
    audio,
    analyzing,
    analysisMode: session.analysisMode,
    hasAnalysis: session.analysis !== null,
    loopScope: mix.loopScope,
    fullLoopStrategy: mix.fullLoopStrategy,
    fullLoopTailMs: mix.fullLoopTailMs,
    fullLoopMicroStretch: mix.fullLoopMicroStretch,
    onFullLoopAnalyzed: handleFullLoopAnalyzed,
    dispatch: loop.dispatch,
    playheadStore: transport.playheadStore,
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
  const handleToggleBeats = useCallback(() => setShowBeats((prev) => !prev), [])
  const handleChangeStart = useCallback(
    (nextStart: number) => loop.updateBounds(Math.min(nextStart, end - MIN_LOOP_GAP_SEC), end, boundsSyncMode),
    [boundsSyncMode, end, loop.updateBounds],
  )
  const handleChangeEnd = useCallback(
    (nextEnd: number) => loop.updateBounds(start, Math.max(nextEnd, start + MIN_LOOP_GAP_SEC), boundsSyncMode),
    [boundsSyncMode, loop.updateBounds, start],
  )
  const handleAnalyzeClick = useCallback(() => void analysisCtrl.handleAnalyze(), [analysisCtrl.handleAnalyze])

  const updateFullLoopConfig = useCallback(
    (patch: Partial<FullLoopRenderConfig>, clearAnalysis = false) => {
      fullLoopRef.current = { ...fullLoopRef.current, ...patch }
      if (clearAnalysis) loop.dispatch({ type: 'ANALYSIS_CLEARED' })
      if (audio) void loop.syncSeamNow(start, end, loop.effectiveCrossfadeMs, session.curve)
    },
    [audio, end, loop.dispatch, loop.effectiveCrossfadeMs, loop.syncSeamNow, session.curve, start],
  )

  const handleChangeLoopScope = useCallback(
    (nextScope: LoopScope) => {
      if (nextScope === mix.loopScope) return
      mix.setLoopScope(nextScope)
      updateFullLoopConfig({ active: nextScope === 'fullTrack' }, true)
    },
    [mix.loopScope, mix.setLoopScope, updateFullLoopConfig],
  )
  const handleChangeFullLoopStrategy = useCallback(
    (strategy: FullLoopStrategy) => {
      if (strategy === mix.fullLoopStrategy) return
      mix.setFullLoopStrategy(strategy)
      if (mix.loopScope === 'fullTrack') updateFullLoopConfig({ strategy })
    },
    [mix.fullLoopStrategy, mix.loopScope, mix.setFullLoopStrategy, updateFullLoopConfig],
  )
  const handleChangeFullLoopMicroStretch = useCallback(
    (enabled: boolean) => {
      mix.setFullLoopMicroStretch(enabled)
      if (mix.loopScope === 'fullTrack') {
        updateFullLoopConfig({ microStretchRatio: enabled ? mix.fullLoopMicroStretchRatio : 1.0 })
      }
    },
    [mix.fullLoopMicroStretchRatio, mix.loopScope, mix.setFullLoopMicroStretch, updateFullLoopConfig],
  )

  const handleSelectCandidateByIndex = useCallback(
    (idx: number): boolean => {
      if (mix.studioMode === 'loop') {
        const c = loop.candidates[idx]
        if (!c) return false
        void analysisCtrl.handleSelectCandidate(c)
        return true
      }
      if (mix.studioMode === 'transition') {
        const c = mix.transition.analysis?.candidates[idx]
        if (!c) return false
        void mix.transition.selectCandidate(c)
        return true
      }
      const c = mix.mashup.analysis?.candidates[idx]
      if (!c) return false
      void mix.mashup.selectCandidate(c)
      return true
    },
    [analysisCtrl.handleSelectCandidate, loop.candidates, mix.mashup, mix.studioMode, mix.transition],
  )

  const transportDisabled =
    mix.studioMode === 'loop'
      ? analyzing
      : mix.studioMode === 'transition'
        ? mix.transition.analyzing || mix.transition.rendering || !mix.transition.preview
        : mix.mashup.analyzing || mix.mashup.rendering || !mix.mashup.preview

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
    candidates: loop.candidates,
    openFile: files.handleOpenFile,
    exportLoop: useCallback(() => { if (!transportDisabled) void files.handleExport() }, [files.handleExport, transportDisabled]),
    togglePlay: useCallback(() => { if (!transportDisabled) void transport.handleTogglePlay() }, [transport.handleTogglePlay, transportDisabled]),
    auditionSeam: handleAuditionActive,
    toggleMute: transport.handleToggleMute,
    selectCandidate: analysisCtrl.handleSelectCandidate,
    selectCandidateByIndex: handleSelectCandidateByIndex,
    openHelp: handleShowHelp,
  })

  return (
    <div className={`app-shell ${files.isDragging ? 'is-dragging' : ''}`}>
      <TitleBar
        audio={audio}
        studioMode={mix.studioMode}
        onChangeStudioMode={(nextMode) => void mix.setStudioMode(nextMode)}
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
          {mix.studioMode === 'loop' ? (
            <main className="workspace">
              <h1 className="sr-only">{t.workspaceHeading}</h1>
              <div className="workspace-main">
                <WaveformCanvas
                  peaks={audio.peaks}
                  duration={loop.duration}
                  start={start}
                  end={end}
                  crossfadeMs={loop.effectiveCrossfadeMs}
                  playheadStore={transport.playheadStore}
                  beatTimes={loop.beatTimes}
                  beatsPerBar={session.analysis?.beatsPerBar ?? null}
                  downbeatOffset={session.analysis?.downbeatOffset ?? 0}
                  regime={session.analysis?.regime ?? null}
                  showBeats={showBeats}
                  disabled={analyzing}
                  shortcutsBlocked={shortcutsBlocked}
                  onChangeBounds={loop.updateBounds}
                  onCommitBounds={loop.commitBounds}
                  onSeek={transport.handleSeek}
                  onToggleBeats={handleToggleBeats}
                />
                <SeamInspector
                  preview={session.seamPreview}
                  seamMetrics={loop.activeSeamMetrics}
                  start={start}
                  end={end}
                  duration={loop.duration}
                  crossfadeMs={loop.effectiveCrossfadeMs}
                  curve={session.curve}
                  disabled={analyzing}
                  onChangeStart={handleChangeStart}
                  onChangeEnd={handleChangeEnd}
                  onSnapBoundary={loop.handleSnapBoundary}
                  onChangeCrossfade={loop.handleChangeCrossfade}
                  onCommitCrossfade={loop.handleCommitCrossfade}
                  onChangeCurve={loop.handleChangeCurve}
                />
              </div>
              <aside className="workspace-sidebar">
                <CandidateSidebar
                  candidates={loop.candidates}
                  selectedId={session.selectedCandidateId}
                  analyzing={analyzing}
                  progress={session.progress}
                  progressStage={session.progressStage}
                  bpm={session.analysis?.bpm ?? null}
                  beatsPerBar={session.analysis?.beatsPerBar ?? null}
                  analysisMode={session.analysisMode}
                  regime={session.analysis?.regime ?? null}
                  meterConfidence={session.analysis?.meterConfidence ?? null}
                  bpmConfidence={session.analysis?.bpmConfidence ?? null}
                  loopScope={mix.loopScope}
                  fullLoopStrategy={mix.fullLoopStrategy}
                  fullLoopMicroStretch={mix.fullLoopMicroStretch}
                  onChangeLoopScope={handleChangeLoopScope}
                  onChangeFullLoopStrategy={handleChangeFullLoopStrategy}
                  onChangeFullLoopMicroStretch={handleChangeFullLoopMicroStretch}
                  onChangeAnalysisMode={analysisCtrl.handleChangeAnalysisMode}
                  onAnalyze={handleAnalyzeClick}
                  onCancelAnalysis={analysisCtrl.handleCancelAnalysis}
                  onSelectCandidate={analysisCtrl.handleSelectCandidate}
                />
              </aside>
            </main>
          ) : mix.studioMode === 'transition' ? (
            <TransitionWorkspace
              audioA={audio}
              audioB={mix.secondaryAudio}
              isLoadingTrackB={mix.isLoadingSecondary}
              trackBError={mix.secondaryLoadError}
              config={mix.transition.config}
              analysis={mix.transition.analysis}
              selectedId={mix.transition.selectedId}
              pitchShiftB={mix.transition.pitchShiftB}
              preview={mix.transition.preview}
              analyzing={mix.transition.analyzing}
              rendering={mix.transition.rendering}
              progress={mix.mixProgress}
              progressStage={mix.mixProgressStage}
              onLoadTrackB={() => void mix.handleLoadTrackB()}
              onClearTrackB={() => void mix.handleClearTrackB()}
              onAnalyze={() => void mix.transition.analyze()}
              onCancelAnalysis={() => void mix.handleCancelMixAnalysis()}
              onSelectCandidate={(cand) => void mix.transition.selectCandidate(cand)}
              onChangeStyle={mix.transition.changeStyle}
              onChangeOverlapBars={mix.transition.changeBars}
              onToggleKeyMatch={mix.transition.toggleKeyMatch}
              onToggleTempoRamp={mix.transition.toggleTempoRamp}
              onChangePitchB={mix.transition.changePitchB}
            />
          ) : (
            <MashupWorkspace
              audioA={audio}
              audioB={mix.secondaryAudio}
              isLoadingTrackB={mix.isLoadingSecondary}
              trackBError={mix.secondaryLoadError}
              analysis={mix.mashup.analysis}
              selectedId={mix.mashup.selectedId}
              params={mix.mashup.params}
              preview={mix.mashup.preview}
              analyzing={mix.mashup.analyzing}
              rendering={mix.mashup.rendering}
              progress={mix.mixProgress}
              progressStage={mix.mixProgressStage}
              onLoadTrackB={() => void mix.handleLoadTrackB()}
              onClearTrackB={() => void mix.handleClearTrackB()}
              onAnalyze={() => void mix.mashup.analyze()}
              onCancelAnalysis={() => void mix.handleCancelMixAnalysis()}
              onSelectCandidate={(cand) => void mix.mashup.selectCandidate(cand)}
              onUpdateParams={mix.mashup.updateParams}
              onCommitParams={mix.mashup.commitPending}
              onChangeBassSource={mix.mashup.changeBassSource}
            />
          )}

          <TransportBar
            isPlaying={isLoopPlaying}
            audioAvailable={transport.audioAvailable}
            audioError={transport.audioError}
            playheadStore={transport.playheadStore}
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
            showAuditionButton={mix.studioMode !== 'mashup'}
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
        <TrimModal
          pending={pendingAudio}
          isPlaying={transport.isPlaying && transport.playbackMode === 'trim'}
          playheadStore={transport.playheadStore}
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

      {showShortcuts && <ShortcutsDialog onClose={() => setShowShortcuts(false)} />}

      {files.isDragging && audio && (
        <div className="drop-overlay" aria-hidden="true">
          <div className="drop-overlay-card">{t.dropOverlayText}</div>
        </div>
      )}
    </div>
  )
}

export default App
