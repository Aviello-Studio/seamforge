import { memo, useCallback, useMemo, useState } from 'react'
import type {
  AnalysisStageKey,
  AudioSummary,
  TransitionAnalysisResult,
  TransitionCandidate,
  TransitionConfig,
  TransitionPreviewData,
  TransitionStyle,
} from '../api/types'
import type { Canvas2dContext } from '../lib/canvas'
import { clamp, formatTime } from '../lib/format'
import { formatBarsLocalized, interpolate, useI18n } from '../lib/i18n'
import { drawTransitionCurves } from '../lib/mixCanvasDraw'
import {
  buildTransitionTimeline,
  transitionCurveProgress,
  transitionDeckAPlayhead,
  transitionDeckBPlayhead,
  transitionSeekFromDeckA,
  transitionSeekFromDeckB,
} from '../lib/mixTimeline'
import type { PlayheadStore } from '../lib/playheadStore'
import { nudgeCueByBars } from '../lib/transitionCues'
import { MixCurveScope } from './MixCurveScope'
import { MixCandidateItem, MixSidebarShell } from './MixSidebarShell'
import { TransitionControlsPanel } from './TransitionControlsPanel'
import { TransitionDecksPanel } from './TransitionDecksPanel'

const EMPTY_BEATS: readonly number[] = []
const EMPTY_CANDIDATES: readonly TransitionCandidate[] = []

export interface TransitionWorkspaceProps {
  audioA: AudioSummary
  audioB: AudioSummary | null
  isLoadingTrackA: boolean
  isLoadingTrackB: boolean
  trackBError: string | null
  config: TransitionConfig
  analysis: TransitionAnalysisResult | null
  selectedId: number | null
  exitASec?: number | null
  entryBSec?: number | null
  pitchShiftB: number
  preview: TransitionPreviewData | null
  analyzing: boolean
  rendering: boolean
  progress: number
  progressStage: AnalysisStageKey | ''
  playheadStore: PlayheadStore
  onSeek: (timeSec: number) => void
  onLoadTrackA: () => void
  onLoadTrackB: () => void
  onClearTrackB: () => void
  onSwapTracks: () => void
  onAnalyze: () => void
  onCancelAnalysis: () => void
  onSelectCandidate: (candidate: TransitionCandidate) => void
  onPreviewExitA?: (sec: number) => void
  onPreviewEntryB?: (sec: number) => void
  onCommitExitA?: (sec: number) => void
  onCommitEntryB?: (sec: number) => void
  onChangeStyle: (style: TransitionStyle) => void
  onChangeOverlapBars: (bars: number) => void
  onToggleKeyMatch: () => void
  onToggleTempoRamp: () => void
  onChangePitchB: (pitch: number) => void
}

export const TransitionWorkspace = memo(function TransitionWorkspace({
  audioA,
  audioB,
  isLoadingTrackA,
  isLoadingTrackB,
  trackBError,
  config,
  analysis,
  selectedId,
  exitASec = null,
  entryBSec = null,
  pitchShiftB,
  preview,
  analyzing,
  rendering,
  progress,
  progressStage,
  playheadStore,
  onSeek,
  onLoadTrackA,
  onLoadTrackB,
  onClearTrackB,
  onSwapTracks,
  onAnalyze,
  onCancelAnalysis,
  onSelectCandidate,
  onPreviewExitA,
  onPreviewEntryB,
  onCommitExitA,
  onCommitEntryB,
  onChangeStyle,
  onChangeOverlapBars,
  onToggleKeyMatch,
  onToggleTempoRamp,
  onChangePitchB,
}: TransitionWorkspaceProps) {
  const { locale, t } = useI18n()
  const [draggingDeckA, setDraggingDeckA] = useState(false)
  const candidates = analysis?.candidates ?? EMPTY_CANDIDATES
  const selected = candidates.find((c) => c.id === selectedId) ?? null
  const controlsDisabled = analyzing || !audioB
  const deckActionsDisabled = analyzing || rendering || isLoadingTrackA || isLoadingTrackB
  const canSeek = Boolean(preview) && !analyzing && !rendering
  const canDragCues = Boolean(selected) && !analyzing && !rendering

  const activeExitA = exitASec ?? selected?.exitASec ?? null
  const activeEntryB = entryBSec ?? selected?.entryBSec ?? null
  const beatTimesA = analysis?.beatTimesA ?? EMPTY_BEATS
  const beatTimesB = analysis?.beatTimesB ?? EMPTY_BEATS

  const timeline = useMemo(
    () =>
      buildTransitionTimeline(
        audioA.duration,
        audioB?.duration ?? 0,
        selected,
        preview,
        config.enableTempoRamp,
        {
          exitASec: activeExitA,
          entryBSec: activeEntryB,
          useLiveExitA: draggingDeckA || rendering,
        },
      ),
    [
      activeEntryB,
      activeExitA,
      audioA.duration,
      audioB?.duration,
      config.enableTempoRamp,
      draggingDeckA,
      preview,
      rendering,
      selected,
    ],
  )

  const getDeckAPlayheadSec = useCallback(
    (mixPosSec: number) => transitionDeckAPlayhead(timeline, mixPosSec),
    [timeline],
  )
  const getDeckBPlayheadSec = useCallback(
    (mixPosSec: number) => transitionDeckBPlayhead(timeline, mixPosSec),
    [timeline],
  )
  const handleSeekDeckA = useCallback(
    (deckSec: number) => {
      if (preview) onSeek(transitionSeekFromDeckA(timeline, deckSec))
    },
    [onSeek, preview, timeline],
  )
  const handleSeekDeckB = useCallback(
    (deckSec: number) => {
      if (preview) onSeek(transitionSeekFromDeckB(timeline, deckSec))
    },
    [onSeek, preview, timeline],
  )
  const handleNudgeExitABar = useCallback(
    (deltaBars: -1 | 1) => {
      if (activeExitA === null || !onCommitExitA) return
      const next = nudgeCueByBars(
        activeExitA,
        deltaBars,
        beatTimesA,
        analysis?.bpmA ?? null,
        audioA.duration,
      )
      onCommitExitA(next)
    },
    [activeExitA, analysis?.bpmA, audioA.duration, beatTimesA, onCommitExitA],
  )
  const handleNudgeEntryBBar = useCallback(
    (deltaBars: -1 | 1) => {
      if (activeEntryB === null || !audioB || !onCommitEntryB) return
      const next = nudgeCueByBars(
        activeEntryB,
        deltaBars,
        beatTimesB,
        analysis?.bpmB ?? null,
        audioB.duration,
      )
      onCommitEntryB(next)
    },
    [activeEntryB, analysis?.bpmB, audioB, beatTimesB, onCommitEntryB],
  )
  const getCurveProgress = useCallback(
    (mixPosSec: number) => transitionCurveProgress(timeline, mixPosSec),
    [timeline],
  )
  const handleSeekCurve = useCallback(
    (frac: number) => {
      if (!preview || timeline.ovOut <= 1e-6) return
      onSeek(clamp(timeline.transStart + frac * timeline.ovOut, 0, timeline.totalDur))
    },
    [onSeek, preview, timeline],
  )

  const emptyCurveLabel = audioB ? t.transitionEmptyIdle : t.transitionEmptyNoTrackB
  const drawCurve = useCallback(
    (ctx: Canvas2dContext, width: number, height: number) => {
      drawTransitionCurves(ctx, { width, height, preview, emptyLabel: emptyCurveLabel })
    },
    [emptyCurveLabel, preview],
  )
  const emptyMsg = analyzing ? t.transitionEmptyAnalyzing : emptyCurveLabel

  return (
    <main className="workspace" aria-label={t.transitionWorkspaceAria}>
      <h1 className="sr-only">{t.transitionWorkspaceAria}</h1>
      <div className="workspace-main">
        <TransitionDecksPanel
          audioA={audioA}
          audioB={audioB}
          isLoadingTrackB={isLoadingTrackB}
          trackBError={trackBError}
          analysis={analysis}
          hasSelection={Boolean(selected)}
          preview={preview}
          timeline={timeline}
          beatTimesA={beatTimesA}
          beatTimesB={beatTimesB}
          playheadStore={playheadStore}
          canSeek={canSeek}
          canDragCues={canDragCues}
          deckActionsDisabled={deckActionsDisabled}
          getDeckAPlayheadSec={getDeckAPlayheadSec}
          getDeckBPlayheadSec={getDeckBPlayheadSec}
          onSeekDeckA={handleSeekDeckA}
          onSeekDeckB={handleSeekDeckB}
          onPreviewExitA={onPreviewExitA}
          onPreviewEntryB={onPreviewEntryB}
          onCommitExitA={onCommitExitA}
          onCommitEntryB={onCommitEntryB}
          onDraggingDeckAChange={setDraggingDeckA}
          onLoadTrackA={onLoadTrackA}
          onLoadTrackB={onLoadTrackB}
          onClearTrackB={onClearTrackB}
          onSwapTracks={onSwapTracks}
        />

        <section className="panel" aria-label={t.transitionInspectorTitle}>
          <div className="panel-header">
            <div className="seam-header-left">
              <h2 className="panel-title">{t.transitionInspectorTitle}</h2>
              <div className="seam-scope-legend">
                <span className="seam-legend-item">
                  <i className="mix-swatch mix-swatch--a" aria-hidden="true" />
                  {t.trackALabel} {t.transitionLegendLow}
                </span>
                <span className="seam-legend-item">
                  <i className="mix-swatch mix-swatch--b" aria-hidden="true" />
                  {t.trackBLabel} {t.transitionLegendLow}
                </span>
                <span className="seam-legend-item">
                  <i className="mix-swatch mix-swatch--dashed" aria-hidden="true" />
                  {t.transitionLegendHigh}
                </span>
              </div>
            </div>
            {preview && Math.abs(preview.loudnessGainBDb) >= 0.1 && (
              <span className="chip">
                B {preview.loudnessGainBDb > 0 ? '+' : ''}
                {preview.loudnessGainBDb.toFixed(1)} {t.unitDb}
              </span>
            )}
          </div>

          <div className="seam-grid">
            <MixCurveScope
              ariaLabel={t.transitionCurveCanvasAria}
              draw={drawCurve}
              playheadStore={playheadStore}
              getProgress={getCurveProgress}
              onSeekProgress={canSeek ? handleSeekCurve : undefined}
              seekDisabled={!canSeek}
            />

            <TransitionControlsPanel
              config={config}
              exitASec={activeExitA}
              entryBSec={activeEntryB}
              pitchShiftB={pitchShiftB}
              disabled={controlsDisabled}
              cueDisabled={rendering}
              onChangeStyle={onChangeStyle}
              onChangeOverlapBars={onChangeOverlapBars}
              onNudgeExitABar={handleNudgeExitABar}
              onNudgeEntryBBar={handleNudgeEntryBBar}
              onToggleKeyMatch={onToggleKeyMatch}
              onToggleTempoRamp={onToggleTempoRamp}
              onChangePitchB={onChangePitchB}
            />
          </div>
        </section>
      </div>

      <MixSidebarShell
        title={t.transitionSidebarTitle}
        reanalyzeTitle={t.transitionReanalyzeTitle}
        findButtonLabel={t.transitionFindBtn}
        emptyMessage={emptyMsg}
        hasCandidates={candidates.length > 0}
        hasTrackB={Boolean(audioB)}
        analyzing={analyzing}
        rendering={rendering}
        progress={progress}
        progressStage={progressStage}
        bpmA={analysis?.bpmA ?? null}
        bpmB={analysis?.bpmB ?? null}
        keyA={analysis?.keyA ?? null}
        keyB={analysis?.keyB ?? null}
        camelotDistance={analysis?.camelotDistance ?? null}
        recommendedShiftB={analysis?.recommendedPitchShiftB ?? 0}
        onAnalyze={onAnalyze}
        onCancelAnalysis={onCancelAnalysis}
      >
        {candidates.map((cand, idx) => {
          const keyBadge =
            cand.camelotDistance <= 1
              ? t.mixCompatibilityExact
              : cand.pitchShiftB !== 0
                ? interpolate(t.mixCompatibilityShift, {
                    semi: cand.pitchShiftB > 0 ? `+${cand.pitchShiftB}` : `${cand.pitchShiftB}`,
                  })
                : null
          return (
            <MixCandidateItem
              key={cand.id}
              rank={idx + 1}
              title={`${formatTime(cand.exitASec)} → ${formatTime(cand.entryBSec)}`}
              score={cand.confidence}
              metaLeft={formatBarsLocalized(cand.overlapBars, locale)}
              metaRight={formatTime(cand.overlapSec)}
              badgePrimary={keyBadge}
              badgePrimaryTone="is-good"
              vocalClash={cand.vocalClashRisk >= 0.35}
              isSelected={cand.id === selectedId}
              disabled={rendering}
              onSelect={() => onSelectCandidate(cand)}
            />
          )
        })}
      </MixSidebarShell>
    </main>
  )
})
