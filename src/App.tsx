import { useCallback, useState } from 'react'
import { CandidateSidebar } from './components/CandidateSidebar'
import { ConfirmDialog } from './components/ConfirmDialog'
import { EmptyDropzone } from './components/EmptyDropzone'
import { SeamInspector } from './components/SeamInspector'
import { ShortcutsDialog } from './components/ShortcutsDialog'
import { TitleBar } from './components/TitleBar'
import { TransportBar } from './components/TransportBar'
import { TrimModal } from './components/TrimModal'
import { WaveformCanvas } from './components/WaveformCanvas'
import { MIN_LOOP_GAP_SEC } from './lib/analysis'
import { interpolate, useI18n } from './lib/i18n'
import { useAnalysisController } from './lib/useAnalysisController'
import { useLoopSession } from './lib/useLoopSession'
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

  const loop = useLoopSession({ setStatus, flashStatus })
  const { session } = loop
  const { audio, pendingAudio, start, end, analyzing } = session

  const transport = usePlaybackTransport({
    start,
    end,
    curve: session.curve,
    effectiveCrossfadeMs: loop.effectiveCrossfadeMs,
    loopDuration: loop.loopDuration,
    hasAudio: audio !== null,
    isSeamRenderPending: loop.isSeamRenderPending,
    syncSeamNow: loop.syncSeamNow,
    setStatus,
    flashStatus,
  })

  const files = useProjectFiles({
    audio,
    pendingAudio,
    isLoadingFile: session.isLoadingFile,
    analyzing,
    start,
    end,
    effectiveCrossfadeMs: loop.effectiveCrossfadeMs,
    curve: session.curve,
    dispatch: loop.dispatch,
    playheadStore: transport.playheadStore,
    nextAnalysisRunId: loop.nextAnalysisRunId,
    invalidateSeamSync: loop.invalidateSeamSync,
    invalidateSnapSeq: loop.invalidateSnapSeq,
    isSeamRenderPending: loop.isSeamRenderPending,
    syncSeamNow: loop.syncSeamNow,
    bumpSeekSeq: transport.bumpSeekSeq,
    resetTransport: transport.resetTransport,
    setStatus,
    flashStatus,
  })

  const analysisCtrl = useAnalysisController({
    audio,
    analyzing,
    analysisMode: session.analysisMode,
    hasAnalysis: session.analysis !== null,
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

  const handleClearFile = useCallback(
    () => files.setConfirmAction({ type: 'clear' }),
    [files.setConfirmAction],
  )
  const handleShowHelp = useCallback(() => setShowShortcuts(true), [])
  const handleToggleBeats = useCallback(() => setShowBeats((prev) => !prev), [])
  const handleChangeStart = useCallback(
    (nextStart: number) =>
      loop.updateBounds(Math.min(nextStart, end - MIN_LOOP_GAP_SEC), end, boundsSyncMode),
    [boundsSyncMode, end, loop.updateBounds],
  )
  const handleChangeEnd = useCallback(
    (nextEnd: number) =>
      loop.updateBounds(start, Math.max(nextEnd, start + MIN_LOOP_GAP_SEC), boundsSyncMode),
    [boundsSyncMode, loop.updateBounds, start],
  )
  const handleAnalyzeClick = useCallback(() => {
    void analysisCtrl.handleAnalyze()
  }, [analysisCtrl.handleAnalyze])

  const shortcutsBlocked =
    Boolean(pendingAudio) || files.confirmAction !== null || showShortcuts || exportMenuOpen

  useShortcuts({
    blocked: shortcutsBlocked,
    hasAudio: audio !== null,
    candidates: loop.candidates,
    openFile: files.handleOpenFile,
    exportLoop: files.handleExport,
    togglePlay: transport.handleTogglePlay,
    auditionSeam: transport.handleAuditionSeam,
    toggleMute: transport.handleToggleMute,
    selectCandidate: analysisCtrl.handleSelectCandidate,
    openHelp: handleShowHelp,
  })

  return (
    <div className={`app-shell ${files.isDragging ? 'is-dragging' : ''}`}>
      <TitleBar
        audio={audio}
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
                onChangeAnalysisMode={analysisCtrl.handleChangeAnalysisMode}
                onAnalyze={handleAnalyzeClick}
                onCancelAnalysis={analysisCtrl.handleCancelAnalysis}
                onSelectCandidate={analysisCtrl.handleSelectCandidate}
              />
            </aside>
          </main>

          <TransportBar
            isPlaying={isLoopPlaying}
            audioAvailable={transport.audioAvailable}
            audioError={transport.audioError}
            playheadStore={transport.playheadStore}
            start={start}
            end={end}
            loopDuration={loop.loopDuration}
            volume={transport.volume}
            muted={transport.muted}
            exportMode={files.exportMode}
            exportFormat={files.exportFormat}
            exporting={files.exporting}
            disabled={analyzing}
            statusText={statusText}
            onTogglePlay={transport.handleTogglePlay}
            onAuditionSeam={transport.handleAuditionSeam}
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
              : interpolate(t.confirmReplaceDesc, {
                  fileName: audio?.fileName ?? pendingAudio?.fileName ?? '',
                })
          }
          detail={
            files.confirmAction.type === 'replace'
              ? interpolate(t.confirmReplaceDetail, { fileName: files.confirmAction.fileName })
              : undefined
          }
          confirmLabel={
            files.confirmAction.type === 'clear' ? t.confirmClearAction : t.confirmReplaceAction
          }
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
