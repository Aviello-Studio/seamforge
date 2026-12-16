import { memo } from 'react'
import { AlertTriangle, AudioWaveform, RefreshCw, X } from 'lucide-react'
import type {
  AnalysisMode,
  AnalysisRegime,
  AnalysisStageKey,
  FullLoopStrategy,
  LoopCandidate,
  LoopScope,
} from '../api/types'
import {
  classifyVocalCutRisk,
  formatTimeSignature,
  hasVocalCutRisk,
  toPercent,
} from '../lib/analysis'
import { clamp, formatTime } from '../lib/format'
import {
  formatBarsLocalized,
  interpolate,
  translateAnalysisStage,
  type TranslationMap,
  useI18n,
} from '../lib/i18n'

export interface CandidateSidebarProps {
  candidates: LoopCandidate[]
  selectedId: number | null
  analyzing: boolean
  progress: number
  progressStage: AnalysisStageKey | ''
  bpm: number | null
  beatsPerBar: number | null
  analysisMode: AnalysisMode
  regime: AnalysisRegime | null
  meterConfidence?: number | null
  bpmConfidence?: number | null
  loopScope?: LoopScope
  fullLoopStrategy?: FullLoopStrategy
  fullLoopMicroStretch?: boolean
  onChangeLoopScope?: (scope: LoopScope) => void
  onChangeFullLoopStrategy?: (strategy: FullLoopStrategy) => void
  onChangeFullLoopMicroStretch?: (enabled: boolean) => void
  onChangeAnalysisMode: (mode: AnalysisMode) => void
  onAnalyze: () => void
  onCancelAnalysis: () => void
  onSelectCandidate: (candidate: LoopCandidate) => void
}

function confidenceTier(confidence: number): 'is-high' | 'is-mid' | 'is-low' {
  if (confidence >= 85) return 'is-high'
  if (confidence >= 65) return 'is-mid'
  return 'is-low'
}

function getRegimeInfo(
  regime: AnalysisRegime | null,
  bpm: number | null,
  t: TranslationMap,
): { label: string; title: string } | null {
  if (regime === 'metered') {
    return bpm === null ? { label: t.sidebarRegimeMetered, title: t.sidebarRegimeMeteredTitle } : null
  }
  if (regime === 'elasticRubato') {
    return { label: t.sidebarRegimeRubato, title: t.sidebarRegimeRubatoTitle }
  }
  if (regime === 'beatlessContinuous') {
    return { label: t.sidebarRegimeBeatless, title: t.sidebarRegimeBeatlessTitle }
  }
  return null
}

export const CandidateSidebar = memo(function CandidateSidebar({
  candidates,
  selectedId,
  analyzing,
  progress,
  progressStage,
  bpm,
  beatsPerBar,
  analysisMode,
  regime,
  meterConfidence = null,
  bpmConfidence = null,
  loopScope = 'section',
  fullLoopStrategy = 'edgeWrap',
  fullLoopMicroStretch = true,
  onChangeLoopScope,
  onChangeFullLoopStrategy,
  onChangeFullLoopMicroStretch,
  onChangeAnalysisMode,
  onAnalyze,
  onCancelAnalysis,
  onSelectCandidate,
}: CandidateSidebarProps) {
  const { locale, t } = useI18n()
  const progressPct = Math.round(clamp(progress, 0, 1) * 100)
  const translatedStage = translateAnalysisStage(progressStage, t) || t.sidebarAnalyzingFallback
  const timeSignature = formatTimeSignature(beatsPerBar)
  const regimeInfo = getRegimeInfo(regime, bpm, t)

  const modeOptions: { mode: AnalysisMode; label: string; title: string }[] = [
    { mode: 'auto', label: t.sidebarModeAuto, title: t.sidebarModeAutoTitle },
    { mode: 'rhythmic', label: t.sidebarModeRhythmic, title: t.sidebarModeRhythmicTitle },
    { mode: 'vocal', label: t.sidebarModeVocal, title: t.sidebarModeVocalTitle },
    { mode: 'ambient', label: t.sidebarModeAmbient, title: t.sidebarModeAmbientTitle },
  ]

  const bpmTooltipParts: string[] = []
  if (bpm !== null && bpmConfidence != null) {
    bpmTooltipParts.push(`${bpm.toFixed(1)} BPM (${toPercent(bpmConfidence)}%)`)
  }
  if (meterConfidence != null && timeSignature) {
    bpmTooltipParts.push(`${timeSignature} (${toPercent(meterConfidence)}%)`)
  }
  const bpmTooltip = bpmTooltipParts.join(' · ') || undefined

  const hasResults = candidates.length > 0

  return (
    <section className="panel sidebar-panel" aria-label={t.sidebarRegionAria}>
      <div className="panel-header sidebar-header">
        <h2 className="panel-title">{t.sidebarTitle}</h2>
        <div className="sidebar-header-badges">
          {regimeInfo && regime && (
            <span className={`chip regime-badge regime-badge--${regime}`} title={regimeInfo.title}>
              {regimeInfo.label}
            </span>
          )}
          {bpm !== null && bpm > 0 && regime !== 'beatlessContinuous' && (
            <span className="sidebar-bpm-meta" title={bpmTooltip}>
              {bpm.toFixed(1)} BPM{timeSignature ? ` · ${timeSignature}` : ''}
            </span>
          )}
        </div>
      </div>

      <div className="sidebar-action">
        {onChangeLoopScope && (
          <div className="sidebar-scope-block">
            <div className="mix-seg-group mix-seg-group--2" role="group" aria-label={t.loopScopeAria}>
              <button
                type="button"
                className={`mix-seg-btn ${loopScope === 'section' ? 'is-active' : ''}`}
                aria-pressed={loopScope === 'section'}
                disabled={analyzing}
                title={t.loopScopeSectionTitle}
                onClick={() => onChangeLoopScope('section')}
              >
                {t.loopScopeSection}
              </button>
              <button
                type="button"
                className={`mix-seg-btn ${loopScope === 'fullTrack' ? 'is-active' : ''}`}
                aria-pressed={loopScope === 'fullTrack'}
                disabled={analyzing}
                title={t.loopScopeFullTrackTitle}
                onClick={() => onChangeLoopScope('fullTrack')}
              >
                {t.loopScopeFullTrack}
              </button>
            </div>

            {loopScope === 'fullTrack' && (
              <div className="sidebar-fullloop-row">
                {onChangeFullLoopStrategy && (
                  <div
                    className="mix-seg-group mix-seg-group--2 sidebar-strategy-toggle"
                    role="group"
                    aria-label={t.fullLoopStrategyAria}
                  >
                    <button
                      type="button"
                      className={`mix-seg-btn ${fullLoopStrategy === 'edgeWrap' ? 'is-active' : ''}`}
                      aria-pressed={fullLoopStrategy === 'edgeWrap'}
                      disabled={analyzing}
                      title={t.fullLoopEdgeWrapTitle}
                      onClick={() => onChangeFullLoopStrategy('edgeWrap')}
                    >
                      {t.fullLoopEdgeWrap}
                    </button>
                    <button
                      type="button"
                      className={`mix-seg-btn ${fullLoopStrategy === 'tailFoldback' ? 'is-active' : ''}`}
                      aria-pressed={fullLoopStrategy === 'tailFoldback'}
                      disabled={analyzing}
                      title={t.fullLoopTailFoldbackTitle}
                      onClick={() => onChangeFullLoopStrategy('tailFoldback')}
                    >
                      {t.fullLoopTailFoldback}
                    </button>
                  </div>
                )}
                {onChangeFullLoopMicroStretch && (
                  <button
                    type="button"
                    className={`mix-pill-toggle sidebar-microlock-btn ${fullLoopMicroStretch ? 'is-active' : ''}`}
                    aria-pressed={fullLoopMicroStretch}
                    disabled={analyzing}
                    title={t.fullLoopMicroLockTitle}
                    onClick={() => onChangeFullLoopMicroStretch(!fullLoopMicroStretch)}
                  >
                    {t.fullLoopMicroLock}
                  </button>
                )}
              </div>
            )}
          </div>
        )}

        <span className="sidebar-mode-label">{t.sidebarModeLabel}</span>
        <div className="sidebar-mode-row">
          <div className="mode-toggle" role="group" aria-label={t.sidebarModeAria}>
            {modeOptions.map((opt) => (
              <button
                key={opt.mode}
                type="button"
                className={`mode-toggle-btn ${analysisMode === opt.mode ? 'is-active' : ''}`}
                aria-pressed={analysisMode === opt.mode}
                disabled={analyzing}
                title={opt.title}
                onClick={() => onChangeAnalysisMode(opt.mode)}
              >
                {opt.label}
              </button>
            ))}
          </div>

          {hasResults && !analyzing && (
            <button
              type="button"
              className="btn btn--ghost btn--icon sidebar-refresh-btn"
              onClick={onAnalyze}
              title={t.sidebarReanalyzeTitle}
              aria-label={t.sidebarReanalyzeTitle}
            >
              <RefreshCw size={13} strokeWidth={1.9} aria-hidden="true" />
            </button>
          )}
        </div>

        {analyzing ? (
          <div className="analysis-progress">
            <div className="analysis-progress-meta">
              <span
                className="analysis-progress-stage"
                role="status"
                aria-live="polite"
                aria-atomic="true"
              >
                {translatedStage}
              </span>
              <span className="analysis-progress-pct">{progressPct}%</span>
            </div>
            <div
              className="analysis-progress-track"
              role="progressbar"
              aria-label={t.sidebarProgressAria}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={progressPct}
            >
              <div className="analysis-progress-fill" style={{ width: `${progressPct}%` }} />
            </div>
            <button type="button" className="btn sidebar-action-btn" onClick={onCancelAnalysis}>
              <X size={14} strokeWidth={1.85} aria-hidden="true" />
              <span>{t.sidebarCancel}</span>
            </button>
          </div>
        ) : !hasResults ? (
          <button
            type="button"
            className="btn btn--primary sidebar-action-btn"
            onClick={onAnalyze}
          >
            <AudioWaveform size={14} strokeWidth={1.9} aria-hidden="true" />
            <span>{loopScope === 'fullTrack' ? t.sidebarFindFullLoop : t.sidebarFindSeams}</span>
          </button>
        ) : null}
      </div>

      {!hasResults ? (
        <div className="sidebar-empty">
          <p>
            {analyzing
              ? t.sidebarEmptyAnalyzing
              : loopScope === 'fullTrack'
                ? t.sidebarEmptyFullTrackIdle
                : t.sidebarEmptyIdle}
          </p>
        </div>
      ) : (
        <ul className="candidate-list">
          {candidates.map((candidate, index) => {
            const isSelected = selectedId === candidate.id
            const conf = Math.round(clamp(candidate.confidence, 0, 100))
            const curveTitle =
              candidate.curve === 'constantGain' ? t.seamCurveLinear : t.seamCurveSmooth
            const showVocalRiskCue = hasVocalCutRisk(candidate.seamMetrics)
            const vocalRiskTone = classifyVocalCutRisk(candidate.seamMetrics.vocalCutRisk)

            return (
              <li key={candidate.id} className="candidate-list-item">
                <button
                  type="button"
                  className={`candidate-card ${isSelected ? 'is-selected' : ''}`}
                  aria-pressed={isSelected}
                  onClick={() => onSelectCandidate(candidate)}
                >
                  <div className="candidate-card-top">
                    <span className="candidate-index">
                      <kbd className="kbd candidate-rank">{index + 1}</kbd>
                      <span className="candidate-card-range">
                        {formatTime(candidate.start)} → {formatTime(candidate.end)}
                      </span>
                    </span>
                    <span
                      className={`candidate-confidence ${confidenceTier(conf)}`}
                      title={interpolate(t.sidebarMatchTitle, { score: conf })}
                    >
                      {conf}%
                    </span>
                  </div>

                  <div className="candidate-card-meta">
                    <span>
                      {candidate.bars !== null ? `${formatBarsLocalized(candidate.bars, locale)} · ` : ''}
                      {formatTime(candidate.loopDuration)}
                    </span>
                    <span className="candidate-card-fade" title={curveTitle}>
                      {Math.round(candidate.crossfadeMs)} {t.unitMs}
                    </span>
                  </div>

                  {showVocalRiskCue && (
                    <div className="candidate-cues">
                      <span className={`candidate-cue ${vocalRiskTone}`}>
                        <AlertTriangle size={11} strokeWidth={2} aria-hidden="true" />
                        <span>{t.seamVocalWarning}</span>
                      </span>
                    </div>
                  )}
                </button>
              </li>
            )
          })}
        </ul>
      )}
    </section>
  )
})
