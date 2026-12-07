import { AlertTriangle, RefreshCw, Sparkles, X } from 'lucide-react'
import type { AnalysisMode, AnalysisRegime, LoopCandidate } from '../api/types'
import { classifyVocalCutRisk, formatTimeSignature } from '../lib/analysis'
import { clamp, formatTime } from '../lib/format'
import {
  formatBarsLocalized,
  translateAnalysisStage,
  type TranslationMap,
  useI18n,
} from '../lib/i18n'

export interface CandidateSidebarProps {
  candidates: LoopCandidate[]
  selectedId: number | null
  analyzing: boolean
  progress: number
  progressStage: string
  bpm: number | null
  beatsPerBar: number | null
  hasAudio: boolean
  analysisMode: AnalysisMode
  regime: AnalysisRegime | null
  meterConfidence?: number | null
  bpmConfidence?: number | null
  onChangeAnalysisMode: (mode: AnalysisMode) => void
  onAnalyze: () => void
  onCancelAnalysis: () => void
  onSelectCandidate: (candidate: LoopCandidate) => void
}

function toPercent(value: number): number {
  if (!Number.isFinite(value)) return 0
  const normalized = value <= 1.001 ? value * 100 : value
  return Math.round(clamp(normalized, 0, 100))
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

export function CandidateSidebar({
  candidates,
  selectedId,
  analyzing,
  progress,
  progressStage,
  bpm,
  beatsPerBar,
  hasAudio,
  analysisMode,
  regime,
  meterConfidence = null,
  bpmConfidence = null,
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
          {bpm !== null && regime !== 'beatlessContinuous' && (
            <span className="sidebar-bpm-meta" title={bpmTooltip}>
              {bpm.toFixed(1)} BPM{timeSignature ? ` · ${timeSignature}` : ''}
            </span>
          )}
        </div>
      </div>

      <div className="sidebar-action">
        <div className="sidebar-mode-row">
          <div className="mode-toggle" role="group" aria-label={t.sidebarModeAria}>
            {modeOptions.map((opt) => (
              <button
                key={opt.mode}
                type="button"
                className={`mode-toggle-btn ${analysisMode === opt.mode ? 'is-active' : ''}`}
                aria-pressed={analysisMode === opt.mode}
                disabled={analyzing || !hasAudio}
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
              disabled={!hasAudio}
              title={t.sidebarReanalyzeTitle}
              aria-label={t.sidebarReanalyzeTitle}
            >
              <RefreshCw size={13} strokeWidth={1.9} aria-hidden="true" />
            </button>
          )}
        </div>

        {analyzing ? (
          <div className="analysis-progress" role="status" aria-live="polite">
            <div className="analysis-progress-meta">
              <span className="analysis-progress-stage">{translatedStage}</span>
              <span className="analysis-progress-pct">{progressPct}%</span>
            </div>
            <div
              className="analysis-progress-track"
              role="progressbar"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={progressPct}
            >
              <div className="analysis-progress-fill" style={{ width: `${progressPct}%` }} />
            </div>
            <button
              type="button"
              className="btn btn--secondary sidebar-action-btn"
              onClick={onCancelAnalysis}
            >
              <X size={14} strokeWidth={1.85} aria-hidden="true" />
              <span>{t.sidebarCancel}</span>
            </button>
          </div>
        ) : !hasResults ? (
          <button
            type="button"
            className="btn btn--primary sidebar-action-btn"
            onClick={onAnalyze}
            disabled={!hasAudio}
          >
            <Sparkles size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>{t.sidebarFindSeams}</span>
          </button>
        ) : null}
      </div>

      {!hasResults ? (
        <div className="sidebar-empty">
          <p>{analyzing ? t.sidebarEmptyAnalyzing : t.sidebarEmptyIdle}</p>
        </div>
      ) : (
        <div className="candidate-list" role="list">
          {candidates.map((candidate, index) => {
            const isSelected = selectedId === candidate.id
            const conf = Math.round(clamp(candidate.confidence, 0, 100))
            const curveTitle =
              candidate.curve === 'constantGain' ? t.seamCurveLinear : t.seamCurveSmooth
            const metrics = candidate.seamMetrics
            const showVocalRiskCue = metrics !== undefined && toPercent(metrics.vocalCutRisk) >= 25
            const vocalRiskTone = metrics ? classifyVocalCutRisk(metrics.vocalCutRisk) : ''

            return (
              <button
                key={candidate.id}
                type="button"
                role="listitem"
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
                  <span className={`candidate-confidence ${confidenceTier(conf)}`}>
                    <i className="quality-dot" aria-hidden="true" />
                    <span>{conf}%</span>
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
            )
          })}
        </div>
      )}
    </section>
  )
}
