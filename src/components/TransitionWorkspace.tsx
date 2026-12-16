import { memo, useCallback } from 'react'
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
import { formatTime } from '../lib/format'
import { formatBarsLocalized, interpolate, useI18n } from '../lib/i18n'
import { drawTransitionCurves } from '../lib/mixCanvasDraw'
import { CompactDeckRow, MixCurveScope, TrackBEmptyCard } from './MixDeckPanel'
import { MixCandidateItem, MixSidebarShell, MixStepper } from './MixSidebarShell'

export interface TransitionWorkspaceProps {
  audioA: AudioSummary
  audioB: AudioSummary | null
  isLoadingTrackB: boolean
  trackBError: string | null
  config: TransitionConfig
  analysis: TransitionAnalysisResult | null
  selectedId: number | null
  pitchShiftB: number
  preview: TransitionPreviewData | null
  analyzing: boolean
  rendering: boolean
  progress: number
  progressStage: AnalysisStageKey | ''
  onLoadTrackB: () => void
  onClearTrackB: () => void
  onAnalyze: () => void
  onCancelAnalysis: () => void
  onSelectCandidate: (candidate: TransitionCandidate) => void
  onChangeStyle: (style: TransitionStyle) => void
  onChangeOverlapBars: (bars: number) => void
  onToggleKeyMatch: () => void
  onToggleTempoRamp: () => void
  onChangePitchB: (pitch: number) => void
}

const OVERLAP_BAR_OPTIONS = [4, 8, 16] as const

export const TransitionWorkspace = memo(function TransitionWorkspace({
  audioA,
  audioB,
  isLoadingTrackB,
  trackBError,
  config,
  analysis,
  selectedId,
  pitchShiftB,
  preview,
  analyzing,
  rendering,
  progress,
  progressStage,
  onLoadTrackB,
  onClearTrackB,
  onAnalyze,
  onCancelAnalysis,
  onSelectCandidate,
  onChangeStyle,
  onChangeOverlapBars,
  onToggleKeyMatch,
  onToggleTempoRamp,
  onChangePitchB,
}: TransitionWorkspaceProps) {
  const { locale, t } = useI18n()
  const candidates = analysis?.candidates ?? []
  const selected = candidates.find((c) => c.id === selectedId) ?? null
  const controlsDisabled = analyzing || !audioB
  const activeOverlapSec = preview
    ? Math.max(0, preview.transitionEndSec - preview.transitionStartSec)
    : (selected?.overlapSec ?? 0)
  const emptyCurveLabel = audioB ? t.transitionEmptyIdle : t.transitionEmptyNoTrackB

  const drawCurve = useCallback(
    (ctx: Canvas2dContext, width: number, height: number) => {
      drawTransitionCurves(ctx, { width, height, preview, emptyLabel: emptyCurveLabel })
    },
    [emptyCurveLabel, preview],
  )

  const styleOptions: { style: TransitionStyle; label: string }[] = [
    { style: 'eqBassSwap', label: t.transitionStyleBassSwap },
    { style: 'smoothCrossfade', label: t.transitionStyleSmooth },
    { style: 'filterSweep', label: t.transitionStyleFilter },
    { style: 'echoOut', label: t.transitionStyleEcho },
  ]
  const pitchText = `${pitchShiftB > 0 ? `+${pitchShiftB}` : pitchShiftB} ${t.unitSemitones}`
  const emptyMsg = analyzing ? t.transitionEmptyAnalyzing : emptyCurveLabel

  return (
    <main className="workspace" aria-label={t.transitionWorkspaceAria}>
      <h1 className="sr-only">{t.transitionWorkspaceAria}</h1>
      <div className="workspace-main">
        <section className="panel mix-decks-panel" aria-label={t.transitionDecksTitle}>
          <div className="panel-header">
            <h2 className="panel-title">{t.transitionDecksTitle}</h2>
            {preview && (
              <div className="mix-header-meta">
                <span className="chip">{formatTime(preview.totalDurationSec)}</span>
              </div>
            )}
          </div>
          <div className="mix-decks-body">
            <CompactDeckRow
              deckTag="A"
              trackLabel={t.trackALabel}
              audio={audioA}
              waveColor="#56a0e6"
              activeStart={0}
              activeEnd={selected ? selected.exitASec : audioA.duration}
              markerSec={selected ? selected.exitASec : null}
              markerColor="#e89d3e"
              markerLabel={t.transitionExitLabel}
              fadeZone={
                selected
                  ? {
                      startSec: Math.max(0, selected.exitASec - activeOverlapSec),
                      endSec: selected.exitASec,
                      color: 'rgba(232, 157, 62, 0.14)',
                    }
                  : null
              }
              canvasAriaLabel={t.transitionDeckACanvasAria}
            />
            {audioB ? (
              <CompactDeckRow
                deckTag="B"
                trackLabel={t.trackBLabel}
                audio={audioB}
                waveColor="#e89d3e"
                activeStart={selected ? selected.entryBSec : 0}
                activeEnd={audioB.duration}
                markerSec={selected ? selected.entryBSec : null}
                markerColor="#4bc48b"
                markerLabel={t.transitionEntryLabel}
                fadeZone={
                  selected
                    ? {
                        startSec: selected.entryBSec,
                        endSec: Math.min(audioB.duration, selected.entryBSec + activeOverlapSec),
                        color: 'rgba(75, 196, 139, 0.14)',
                      }
                    : null
                }
                canvasAriaLabel={t.transitionDeckBCanvasAria}
                onChangeTrack={onLoadTrackB}
                onClearTrack={onClearTrackB}
                disabled={analyzing || rendering || isLoadingTrackB}
              />
            ) : (
              <TrackBEmptyCard
                isLoading={isLoadingTrackB}
                errorMessage={trackBError}
                onLoadTrackB={onLoadTrackB}
              />
            )}
          </div>
        </section>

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
            <MixCurveScope ariaLabel={t.transitionCurveCanvasAria} draw={drawCurve} />

            <div className="mix-controls">
              <div className="mix-control-block">
                <span className="boundary-label">{t.transitionStyleLabel}</span>
                <div
                  className="mix-seg-group mix-seg-group--4"
                  role="group"
                  aria-label={t.transitionStyleAria}
                >
                  {styleOptions.map((opt) => (
                    <button
                      key={opt.style}
                      type="button"
                      className={`mix-seg-btn ${config.style === opt.style ? 'is-active' : ''}`}
                      aria-pressed={config.style === opt.style}
                      disabled={controlsDisabled}
                      onClick={() => onChangeStyle(opt.style)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="mix-control-row">
                <span className="boundary-label">{t.transitionBarsLabel}</span>
                <div
                  className="mix-seg-group mix-seg-group--3"
                  role="group"
                  aria-label={t.transitionBarsAria}
                >
                  {OVERLAP_BAR_OPTIONS.map((bars) => (
                    <button
                      key={bars}
                      type="button"
                      className={`mix-seg-btn ${config.overlapBars === bars ? 'is-active' : ''}`}
                      aria-pressed={config.overlapBars === bars}
                      disabled={controlsDisabled}
                      onClick={() => onChangeOverlapBars(bars)}
                    >
                      {bars}
                    </button>
                  ))}
                </div>
              </div>

              <div className="mix-control-row">
                <div className="mix-toggle-pair">
                  <button
                    type="button"
                    className={`mix-pill-toggle ${config.enableKeyMatch ? 'is-active' : ''}`}
                    aria-pressed={config.enableKeyMatch}
                    disabled={controlsDisabled}
                    title={t.transitionKeyMatchTitle}
                    onClick={onToggleKeyMatch}
                  >
                    {t.transitionKeyMatch}
                  </button>
                  <button
                    type="button"
                    className={`mix-pill-toggle ${config.enableTempoRamp ? 'is-active' : ''}`}
                    aria-pressed={config.enableTempoRamp}
                    disabled={controlsDisabled}
                    title={t.transitionTempoRampTitle}
                    onClick={onToggleTempoRamp}
                  >
                    {t.transitionTempoRamp}
                  </button>
                </div>

                <MixStepper
                  label={t.transitionPitchBLabel}
                  ariaLabel={t.transitionPitchBAria}
                  value={pitchShiftB}
                  min={-2}
                  max={2}
                  valueText={pitchText}
                  disabled={controlsDisabled}
                  onChange={onChangePitchB}
                />
              </div>
            </div>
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
