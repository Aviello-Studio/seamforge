import type React from 'react'
import { memo, useCallback } from 'react'
import type {
  AnalysisStageKey,
  AudioSummary,
  BassSource,
  MashupAnalysisResult,
  MashupCandidate,
  MashupPreviewData,
  MashupRenderParams,
  MashupRole,
} from '../api/types'
import type { Canvas2dContext } from '../lib/canvas'
import { clamp, formatTime } from '../lib/format'
import { formatBarsLocalized, interpolate, useI18n } from '../lib/i18n'
import { drawMashupCurves } from '../lib/mixCanvasDraw'
import { CompactDeckRow, MixCurveScope, TrackBEmptyCard } from './MixDeckPanel'
import { MixBpmInput, MixCandidateItem, MixSidebarShell, MixStepper } from './MixSidebarShell'

export interface MashupWorkspaceProps {
  audioA: AudioSummary
  audioB: AudioSummary | null
  isLoadingTrackB: boolean
  trackBError: string | null
  analysis: MashupAnalysisResult | null
  selectedId: number | null
  params: MashupRenderParams
  preview: MashupPreviewData | null
  analyzing: boolean
  rendering: boolean
  progress: number
  progressStage: AnalysisStageKey | ''
  onLoadTrackB: () => void
  onClearTrackB: () => void
  onAnalyze: () => void
  onCancelAnalysis: () => void
  onSelectCandidate: (candidate: MashupCandidate) => void
  onUpdateParams: (patch: Partial<MashupRenderParams>, mode?: 'immediate' | 'debounced') => void
  onCommitParams: () => void
  onChangeBassSource: (source: BassSource) => void
}

const ROLE_OPTIONS: readonly MashupRole[] = ['aBeatBVocal', 'bBeatAVocal', 'harmonicBlend', 'custom']

export const MashupWorkspace = memo(function MashupWorkspace({
  audioA,
  audioB,
  isLoadingTrackB,
  trackBError,
  analysis,
  selectedId,
  params,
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
  onUpdateParams,
  onCommitParams,
  onChangeBassSource,
}: MashupWorkspaceProps) {
  const { locale, t } = useI18n()
  const candidates = analysis?.candidates ?? []
  const controlsDisabled = analyzing || !audioB
  const emptyCurveLabel = audioB ? t.mashupEmptyIdle : t.mashupEmptyNoTrackB

  const handleBpmChangeValid = useCallback(
    (bpm: number) => onUpdateParams({ targetBpm: bpm }, 'debounced'),
    [onUpdateParams],
  )
  const handleBpmCommit = useCallback(
    (clamped: number | null) => {
      if (clamped !== null) onUpdateParams({ targetBpm: clamped }, 'immediate')
      else onCommitParams()
    },
    [onCommitParams, onUpdateParams],
  )

  const drawCurve = useCallback(
    (ctx: Canvas2dContext, width: number, height: number) => {
      drawMashupCurves(ctx, { width, height, preview, emptyLabel: emptyCurveLabel })
    },
    [emptyCurveLabel, preview],
  )

  const roleLabels: Record<MashupRole, string> = {
    aBeatBVocal: t.mashupRoleABeatBVocal,
    bBeatAVocal: t.mashupRoleBBeatAVocal,
    harmonicBlend: t.mashupRoleBlend,
    custom: t.mashupRoleCustom,
  }
  const bassOptions: { source: BassSource; label: string }[] = [
    { source: 'auto', label: t.mashupBassAuto },
    { source: 'trackA', label: t.mashupBassA },
    { source: 'trackB', label: t.mashupBassB },
    { source: 'both', label: t.mashupBassBoth },
  ]

  const balancePctB = Math.round(clamp(params.balance, 0, 1) * 100)
  const separationPct = Math.round(clamp(params.separationStrength, 0, 1) * 100)
  const duckingPct = clamp((params.duckingDb / 12) * 100, 0, 100)
  const formatSemi = (n: number) => `${n > 0 ? `+${n}` : n} ${t.unitSemitones}`
  const emptyMsg = analyzing ? t.mashupEmptyAnalyzing : emptyCurveLabel

  const sliders = [
    {
      id: 'mashup-balance', label: t.mashupBalanceLabel, aria: t.mashupBalanceAria,
      output: `A ${100 - balancePctB} / B ${balancePctB}`,
      min: 0, max: 1, step: 0.02, value: params.balance, pct: `${balancePctB}%`,
      onChange: (v: number) => onUpdateParams({ balance: v }, 'debounced'),
    },
    {
      id: 'mashup-separation', label: t.mashupSeparationLabel, aria: t.mashupSeparationAria,
      output: `${separationPct}%`,
      min: 0, max: 1, step: 0.05, value: params.separationStrength, pct: `${separationPct}%`,
      onChange: (v: number) => onUpdateParams({ separationStrength: v }, 'debounced'),
    },
    {
      id: 'mashup-ducking', label: t.mashupDuckingLabel, aria: t.mashupDuckingAria,
      output: `${params.duckingDb.toFixed(1)} ${t.unitDb}`,
      min: 0, max: 12, step: 0.5, value: params.duckingDb, pct: `${duckingPct.toFixed(1)}%`,
      onChange: (v: number) => onUpdateParams({ duckingDb: v }, 'debounced'),
    },
  ]

  return (
    <main className="workspace" aria-label={t.mashupWorkspaceAria}>
      <h1 className="sr-only">{t.mashupWorkspaceAria}</h1>
      <div className="workspace-main">
        <section className="panel mix-decks-panel" aria-label={t.mashupDecksTitle}>
          <div className="panel-header">
            <h2 className="panel-title">{t.mashupDecksTitle}</h2>
            {preview && (
              <div className="mix-header-meta">
                <span className="chip">{preview.effectiveBpm.toFixed(1)} BPM</span>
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
              activeEnd={audioA.duration}
              markerSec={null}
              markerColor="#56a0e6"
              canvasAriaLabel={t.mashupDeckACanvasAria}
            />
            {audioB ? (
              <CompactDeckRow
                deckTag="B"
                trackLabel={t.trackBLabel}
                audio={audioB}
                waveColor="#e89d3e"
                activeStart={Math.max(0, params.offsetBSec)}
                activeEnd={audioB.duration}
                markerSec={params.offsetBSec > 0.05 ? params.offsetBSec : null}
                markerColor="#4bc48b"
                markerLabel="B"
                canvasAriaLabel={t.mashupDeckBCanvasAria}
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

        <section className="panel" aria-label={t.mashupInspectorTitle}>
          <div className="panel-header">
            <div className="seam-header-left">
              <h2 className="panel-title">{t.mashupInspectorTitle}</h2>
              <div className="seam-scope-legend">
                <span className="seam-legend-item">
                  <i className="mix-swatch mix-swatch--a" aria-hidden="true" />
                  {t.mashupLegendA}
                </span>
                <span className="seam-legend-item">
                  <i className="mix-swatch mix-swatch--b" aria-hidden="true" />
                  {t.mashupLegendB}
                </span>
                <span className="seam-legend-item">
                  <i className="mix-swatch mix-swatch--duck" aria-hidden="true" />
                  {t.mashupLegendDuck}
                </span>
              </div>
            </div>
          </div>

          <div className="seam-grid">
            <MixCurveScope ariaLabel={t.mashupCurveCanvasAria} draw={drawCurve} />

            <div className="mix-controls mix-controls--mashup">
              <div className="mix-control-block">
                <span className="boundary-label">{t.mashupRoleLabel}</span>
                <div
                  className="mix-seg-group mix-seg-group--4"
                  role="group"
                  aria-label={t.mashupRoleAria}
                >
                  {ROLE_OPTIONS.map((role) => (
                    <button
                      key={role}
                      type="button"
                      className={`mix-seg-btn ${params.role === role ? 'is-active' : ''}`}
                      aria-pressed={params.role === role}
                      disabled={controlsDisabled}
                      title={roleLabels[role]}
                      onClick={() => onUpdateParams({ role }, 'immediate')}
                    >
                      {roleLabels[role]}
                    </button>
                  ))}
                </div>
              </div>

              <div className="mix-control-row mix-control-row--compact">
                <MixBpmInput
                  label={t.mashupTargetBpmLabel}
                  ariaLabel={t.mashupTargetBpmAria}
                  value={params.targetBpm}
                  disabled={controlsDisabled}
                  onChangeValid={handleBpmChangeValid}
                  onCommit={handleBpmCommit}
                />
                <MixStepper
                  label={t.mashupPitchALabel}
                  ariaLabel={t.mashupPitchALabel}
                  value={params.pitchShiftA}
                  min={-6}
                  max={6}
                  valueText={formatSemi(params.pitchShiftA)}
                  disabled={controlsDisabled}
                  onChange={(pitchShiftA) => onUpdateParams({ pitchShiftA })}
                />
                <MixStepper
                  label={t.mashupPitchBLabel}
                  ariaLabel={t.mashupPitchBLabel}
                  value={params.pitchShiftB}
                  min={-6}
                  max={6}
                  valueText={formatSemi(params.pitchShiftB)}
                  disabled={controlsDisabled}
                  onChange={(pitchShiftB) => onUpdateParams({ pitchShiftB })}
                />
              </div>

              <div className="mix-control-row">
                <span className="boundary-label">{t.mashupBassSourceLabel}</span>
                <div
                  className="mix-seg-group mix-seg-group--4"
                  role="group"
                  aria-label={t.mashupBassSourceAria}
                >
                  {bassOptions.map((opt) => (
                    <button
                      key={opt.source}
                      type="button"
                      className={`mix-seg-btn ${params.bassSource === opt.source ? 'is-active' : ''}`}
                      aria-pressed={params.bassSource === opt.source}
                      disabled={controlsDisabled}
                      onClick={() => onChangeBassSource(opt.source)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="mix-sliders-grid">
                {sliders.map((s) => (
                  <div key={s.id} className="mix-slider-item">
                    <div className="boundary-row-head">
                      <label htmlFor={s.id} className="boundary-label">{s.label}</label>
                      <output htmlFor={s.id} className="boundary-value">{s.output}</output>
                    </div>
                    <input
                      id={s.id}
                      type="range"
                      className="studio-range"
                      min={s.min}
                      max={s.max}
                      step={s.step}
                      value={s.value}
                      disabled={controlsDisabled}
                      aria-label={s.aria}
                      style={{ '--range-progress': s.pct } as React.CSSProperties}
                      onChange={(event) => s.onChange(Number(event.target.value))}
                      onPointerUp={onCommitParams}
                      onKeyUp={onCommitParams}
                      onBlur={onCommitParams}
                    />
                  </div>
                ))}
              </div>
            </div>
          </div>
        </section>
      </div>

      <MixSidebarShell
        title={t.mashupSidebarTitle}
        reanalyzeTitle={t.mashupReanalyzeTitle}
        findButtonLabel={t.mashupFindBtn}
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
        onAnalyze={onAnalyze}
        onCancelAnalysis={onCancelAnalysis}
      >
        {candidates.map((cand, idx) => (
          <MixCandidateItem
            key={cand.id}
            rank={idx + 1}
            title={roleLabels[cand.role]}
            score={cand.mashability}
            metaLeft={`${cand.targetBpm.toFixed(1)} BPM`}
            metaRight={`A ${cand.pitchShiftA >= 0 ? '+' : ''}${cand.pitchShiftA} / B ${cand.pitchShiftB >= 0 ? '+' : ''}${cand.pitchShiftB} ${t.unitSemitones}`}
            badgePrimary={interpolate(t.mashupOffsetLabel, {
              bars: formatBarsLocalized(cand.offsetBarsB, locale),
            })}
            vocalClash={cand.vocalClashRisk >= 0.4}
            isSelected={cand.id === selectedId}
            disabled={rendering}
            onSelect={() => onSelectCandidate(cand)}
          />
        ))}
      </MixSidebarShell>
    </main>
  )
})
