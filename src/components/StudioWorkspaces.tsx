import { lazy, Suspense, useCallback } from 'react'
import type {
  AudioSummary,
  FullLoopStrategy,
  LoopScope,
  TransitionCandidate,
} from '../api/types'
import { useI18n } from '../lib/i18n'
import type { useAnalysisController } from '../lib/useAnalysisController'
import type { useLoopSession } from '../lib/useLoopSession'
import type { useMixStudio } from '../lib/useMixStudio'
import type { PlaybackTransport } from '../lib/usePlaybackTransport'
import { CandidateSidebar } from './CandidateSidebar'
import { SeamInspector } from './SeamInspector'
import { WaveformCanvas } from './WaveformCanvas'

const LazyTransitionWorkspace = lazy(() =>
  import('./TransitionWorkspace').then((m) => ({ default: m.TransitionWorkspace })),
)

export interface StudioWorkspacesProps {
  audio: AudioSummary
  loop: ReturnType<typeof useLoopSession>
  mix: ReturnType<typeof useMixStudio>
  transport: PlaybackTransport
  analysisCtrl: ReturnType<typeof useAnalysisController>
  showBeats: boolean
  shortcutsBlocked: boolean
  onToggleBeats: () => void
  onChangeStart: (nextStart: number) => void
  onChangeEnd: (nextEnd: number) => void
  onAnalyzeClick: () => void
  onChangeLoopScope: (nextScope: LoopScope) => void
  onChangeFullLoopStrategy: (strategy: FullLoopStrategy) => void
  onChangeFullLoopMicroStretch: (enabled: boolean) => void
  onOpenTrackA: () => void
}

export function StudioWorkspaces({
  audio,
  loop,
  mix,
  transport,
  analysisCtrl,
  showBeats,
  shortcutsBlocked,
  onToggleBeats,
  onChangeStart,
  onChangeEnd,
  onAnalyzeClick,
  onChangeLoopScope,
  onChangeFullLoopStrategy,
  onChangeFullLoopMicroStretch,
  onOpenTrackA,
}: StudioWorkspacesProps) {
  const { t } = useI18n()
  const { session } = loop
  const { start, end, analyzing } = session

  const handleLoadTrackB = useCallback(() => {
    void mix.handleLoadTrackB()
  }, [mix.handleLoadTrackB])
  const handleClearTrackB = useCallback(() => {
    void mix.handleClearTrackB()
  }, [mix.handleClearTrackB])
  const handleSwapTracks = useCallback(() => {
    void mix.handleSwapTracks()
  }, [mix.handleSwapTracks])
  const handleAnalyzeTransition = useCallback(() => {
    void mix.transition.analyze()
  }, [mix.transition.analyze])
  const handleCancelMixAnalysis = useCallback(() => {
    void mix.handleCancelMixAnalysis()
  }, [mix.handleCancelMixAnalysis])
  const handleSelectTransitionCandidate = useCallback(
    (cand: TransitionCandidate) => {
      void mix.transition.selectCandidate(cand)
    },
    [mix.transition.selectCandidate],
  )

  if (mix.studioMode === 'loop') {
    return (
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
            onToggleBeats={onToggleBeats}
          />
          <SeamInspector
            preview={session.seamPreview}
            seamMetrics={loop.activeSeamMetrics}
            start={start}
            end={end}
            duration={loop.duration}
            crossfadeMs={loop.effectiveCrossfadeMs}
            curve={session.curve}
            isFullTrack={loop.loopScope === 'fullTrack'}
            disabled={analyzing}
            onChangeStart={onChangeStart}
            onChangeEnd={onChangeEnd}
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
            loopScope={loop.loopScope}
            fullLoopStrategy={loop.fullLoopStrategy}
            fullLoopMicroStretch={loop.fullLoopMicroStretch}
            onChangeLoopScope={onChangeLoopScope}
            onChangeFullLoopStrategy={onChangeFullLoopStrategy}
            onChangeFullLoopMicroStretch={onChangeFullLoopMicroStretch}
            onChangeAnalysisMode={analysisCtrl.handleChangeAnalysisMode}
            onAnalyze={onAnalyzeClick}
            onCancelAnalysis={analysisCtrl.handleCancelAnalysis}
            onSelectCandidate={analysisCtrl.handleSelectCandidate}
          />
        </aside>
      </main>
    )
  }

  return (
    <Suspense fallback={null}>
      <LazyTransitionWorkspace
        audioA={audio}
        audioB={mix.secondaryAudio}
        isLoadingTrackA={session.isLoadingFile}
        isLoadingTrackB={mix.isLoadingSecondary}
        trackBError={mix.secondaryLoadError}
        config={mix.transition.config}
        analysis={mix.transition.analysis}
        selectedId={mix.transition.selectedId}
        exitASec={mix.transition.exitASec}
        entryBSec={mix.transition.entryBSec}
        pitchShiftB={mix.transition.pitchShiftB}
        preview={mix.transition.preview}
        analyzing={mix.transition.analyzing}
        rendering={mix.transition.rendering}
        progress={mix.mixProgress}
        progressStage={mix.mixProgressStage}
        playheadStore={transport.playheadStore}
        onSeek={transport.handleSeek}
        onLoadTrackA={onOpenTrackA}
        onLoadTrackB={handleLoadTrackB}
        onClearTrackB={handleClearTrackB}
        onSwapTracks={handleSwapTracks}
        onAnalyze={handleAnalyzeTransition}
        onCancelAnalysis={handleCancelMixAnalysis}
        onSelectCandidate={handleSelectTransitionCandidate}
        onPreviewExitA={mix.transition.previewExitASec}
        onPreviewEntryB={mix.transition.previewEntryBSec}
        onCommitExitA={mix.transition.setExitASec}
        onCommitEntryB={mix.transition.setEntryBSec}
        onChangeStyle={mix.transition.changeStyle}
        onChangeOverlapBars={mix.transition.changeBars}
        onToggleKeyMatch={mix.transition.toggleKeyMatch}
        onToggleTempoRamp={mix.transition.toggleTempoRamp}
        onChangePitchB={mix.transition.changePitchB}
      />
    </Suspense>
  )
}
