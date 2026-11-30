import { Sparkles, X } from 'lucide-react'
import type { AnalysisMode, AnalysisRegime, LoopCandidate } from '../api/types'
import { classifyVocalCutRisk, formatTimeSignature } from '../lib/analysis'
import { clamp, formatTime } from '../lib/format'
import { formatBarsLocalized, interpolate, translateAnalysisStage, useI18n } from '../lib/i18n'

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

  const modeOptions: { mode: AnalysisMode; label: string; title: string }[] = [
    { mode: 'auto', label: t.sidebarModeAuto, title: t.sidebarModeAutoTitle },
    { mode: 'rhythmic', label: t.sidebarModeRhythmic, title: t.sidebarModeRhythmicTitle },
    { mode: 'vocal', label: t.sidebarModeVocal, title: t.sidebarModeVocalTitle },
    { mode: 'ambient', label: t.sidebarModeAmbient, title: t.sidebarModeAmbientTitle },
  ]

  const regimeInfo =
    regime === 'metered'
      ? { label: t.sidebarRegimeMetered, title: t.sidebarRegimeMeteredTitle }
      : regime === 'elasticRubato'
        ? { label: t.sidebarRegimeRubato, title: t.sidebarRegimeRubatoTitle }
        : regime === 'beatlessContinuous'
          ? { label: t.sidebarRegimeBeatless, title: t.sidebarRegimeBeatlessTitle }
          : null

  return (
    <section className="panel sidebar-panel" aria-label={t.sidebarRegionAria}>
      <div className="panel-header sidebar-header">
        <h2 className="panel-title">{t.sidebarTitle}</h2>
        <div className="sidebar-header-badges">
          {regimeInfo && regime && (
            <span
              className={`chip regime-badge regime-badge--${regime}`}
              title={regimeInfo.title}
            >
              {regimeInfo.label}
            </span>
          )}
          {bpm !== null && regime !== 'beatlessContinuous' && (
            <span
              className="chip chip--accent"
              title={
                [
                  bpmConfidence !== null && bpmConfidence !== undefined
                    ? `${bpm.toFixed(1)} BPM (${toPercent(bpmConfidence)}%)`
                    : null,
                  meterConfidence !== null && meterConfidence !== undefined && timeSignature
                    ? `${timeSignature} (${toPercent(meterConfidence)}%)`
                    : null,
                ]
                  .filter(Boolean)
                  .join(' · ') || undefined
              }
            >
              {bpm.toFixed(1)} BPM{timeSignature ? ` · ${timeSignature}` : ''}
            </span>
          )}
        </div>
      </div>

      <div className="sidebar-action">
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
              <div
                className="analysis-progress-fill"
                style={{ width: `${progressPct}%` }}
              />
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
        ) : (
          <button
            type="button"
            className="btn btn--primary sidebar-action-btn"
            onClick={onAnalyze}
            disabled={!hasAudio}
          >
            <Sparkles size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>{t.sidebarFindSeams}</span>
          </button>
        )}
      </div>

      {candidates.length === 0 ? (
        <div className="sidebar-empty">
          <p>{analyzing ? t.sidebarEmptyAnalyzing : t.sidebarEmptyIdle}</p>
        </div>
      ) : (
        <div className="candidate-list" role="list">
          {candidates.map((candidate, index) => {
            const isSelected = selectedId === candidate.id
            const conf = Math.round(clamp(candidate.confidence, 0, 100))
            const curveShort = candidate.curve === 'constantGain' ? 'CG' : 'EP'
            const curveTitle =
              candidate.curve === 'constantGain' ? 'Constant-Gain' : 'Equal-Power'

            const diagRows = isSelected
              ? [
                  { label: t.sidebarDiagHarmony, value: toPercent(candidate.diagnostics.harmony) },
                  { label: t.sidebarDiagPhrase, value: toPercent(candidate.diagnostics.recurrence) },
                  { label: t.sidebarDiagRhythm, value: toPercent(candidate.diagnostics.rhythm) },
                  { label: t.sidebarDiagPhase, value: toPercent(candidate.diagnostics.phase) },
                  { label: t.sidebarDiagTimbre, value: toPercent(candidate.diagnostics.timbre) },
                ]
              : []

            const vocalRiskPct = candidate.seamMetrics
              ? toPercent(candidate.seamMetrics.vocalCutRisk)
              : 0
            const vocalRiskTone = candidate.seamMetrics
              ? classifyVocalCutRisk(candidate.seamMetrics.vocalCutRisk)
              : ''
            const showVocalRiskCue = candidate.seamMetrics !== undefined && vocalRiskPct >= 20
            const showBarPhaseCue =
              regime !== 'beatlessContinuous' &&
              candidate.barPhase !== undefined &&
              candidate.barPhase > 0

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
                    <kbd className="kbd">{index + 1}</kbd>
                    <span className="candidate-card-range">
                      {formatTime(candidate.start)} → {formatTime(candidate.end)}
                    </span>
                  </span>
                  <span className={`candidate-confidence ${confidenceTier(conf)}`}>
                    {conf}%
                  </span>
                </div>

                <div className="candidate-card-meta">
                  <span>
                    {candidate.bars !== null ? `${formatBarsLocalized(candidate.bars, locale)} · ` : ''}
                    {formatTime(candidate.loopDuration)}
                  </span>
                  <span className="candidate-card-fade" title={curveTitle}>
                    {Math.round(candidate.crossfadeMs)} {t.unitMs} · {curveShort}
                  </span>
                </div>

                {isSelected && (
                  <>
                    <div className="diag-grid" aria-label={t.sidebarDiagAria}>
                      {diagRows.map((row) => (
                        <div key={row.label} className="diag-row">
                          <div className="diag-row-head">
                            <span className="diag-label">{row.label}</span>
                            <span className="diag-value">{row.value}%</span>
                          </div>
                          <span className="diag-bar" aria-hidden="true">
                            <span
                              className="diag-bar-fill"
                              style={{ width: `${row.value}%` }}
                            />
                          </span>
                        </div>
                      ))}
                    </div>

                    {(showVocalRiskCue || showBarPhaseCue) && (
                      <div className="candidate-cues">
                        {showBarPhaseCue && (
                          <span className="candidate-cue">
                            {interpolate(t.sidebarCueBarPhase, { phase: candidate.barPhase! })}
                          </span>
                        )}
                        {showVocalRiskCue && (
                          <span className={`candidate-cue ${vocalRiskTone}`}>
                            {interpolate(t.sidebarCueVocalRisk, { pct: vocalRiskPct })}
                          </span>
                        )}
                      </div>
                    )}
                  </>
                )}
              </button>
            )
          })}
        </div>
      )}
    </section>
  )
}
