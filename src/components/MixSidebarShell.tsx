import type React from 'react'
import { memo, useCallback, useEffect, useState } from 'react'
import { AlertTriangle, AudioWaveform, Minus, Plus, RefreshCw, X } from 'lucide-react'
import type { AnalysisStageKey, MusicalKey } from '../api/types'
import { clamp } from '../lib/format'
import { interpolate, translateAnalysisStage, useI18n } from '../lib/i18n'
import { TrackCompatHeader } from './MixDeckPanel'

export interface MixCandidateItemProps {
  rank: number
  title: string
  score: number
  metaLeft: string
  metaRight: string
  badgePrimary?: string | null
  badgePrimaryTone?: 'is-good' | ''
  vocalClash: boolean
  isSelected: boolean
  disabled: boolean
  onSelect: () => void
}

export const MixCandidateItem = memo(function MixCandidateItem({
  rank,
  title,
  score,
  metaLeft,
  metaRight,
  badgePrimary = null,
  badgePrimaryTone = '',
  vocalClash,
  isSelected,
  disabled,
  onSelect,
}: MixCandidateItemProps) {
  const { t } = useI18n()
  const rounded = Math.round(clamp(score, 0, 100))
  const tier = rounded >= 82 ? 'is-high' : rounded >= 62 ? 'is-mid' : 'is-low'
  return (
    <li className="candidate-list-item">
      <button
        type="button"
        className={`candidate-card ${isSelected ? 'is-selected' : ''}`}
        aria-pressed={isSelected}
        disabled={disabled}
        onClick={onSelect}
      >
        <div className="candidate-card-top">
          <span className="candidate-index">
            <kbd className="kbd candidate-rank">{rank}</kbd>
            <span className="candidate-card-range">{title}</span>
          </span>
          <span
            className={`candidate-confidence ${tier}`}
            title={interpolate(t.mixMatchTitle, { score: rounded })}
          >
            {rounded}%
          </span>
        </div>
        <div className="candidate-card-meta">
          <span>{metaLeft}</span>
          <span className="candidate-card-fade">{metaRight}</span>
        </div>
        <div className="candidate-cues">
          {badgePrimary && <span className={`candidate-cue ${badgePrimaryTone}`}>{badgePrimary}</span>}
          {vocalClash ? (
            <span className="candidate-cue is-mid">
              <AlertTriangle size={10} strokeWidth={2} aria-hidden="true" />
              <span>{t.mixVocalClash}</span>
            </span>
          ) : (
            <span className="candidate-cue is-good">{t.mixVocalSafe}</span>
          )}
        </div>
      </button>
    </li>
  )
})

export interface MixStepperProps {
  label: string
  ariaLabel: string
  value: number
  min: number
  max: number
  valueText: string
  disabled: boolean
  onChange: (next: number) => void
}

export const MixStepper = memo(function MixStepper({
  label,
  ariaLabel,
  value,
  min,
  max,
  valueText,
  disabled,
  onChange,
}: MixStepperProps) {
  return (
    <div className="mix-stepper" role="group" aria-label={ariaLabel}>
      <span className="mix-stepper-label">{label}</span>
      <button
        type="button"
        className="mix-step-btn"
        disabled={disabled || value <= min}
        aria-label={`${label} -1`}
        onClick={() => onChange(clamp(value - 1, min, max))}
      >
        <Minus size={11} strokeWidth={2} aria-hidden="true" />
      </button>
      <span className="mix-stepper-val">{valueText}</span>
      <button
        type="button"
        className="mix-step-btn"
        disabled={disabled || value >= max}
        aria-label={`${label} +1`}
        onClick={() => onChange(clamp(value + 1, min, max))}
      >
        <Plus size={11} strokeWidth={2} aria-hidden="true" />
      </button>
    </div>
  )
})

export interface MixBpmInputProps {
  label: string
  ariaLabel: string
  value: number
  min?: number
  max?: number
  disabled: boolean
  onChangeValid: (bpm: number) => void
  onCommit: (bpm: number | null) => void
}

export const MixBpmInput = memo(function MixBpmInput({
  label,
  ariaLabel,
  value,
  min = 60,
  max = 200,
  disabled,
  onChangeValid,
  onCommit,
}: MixBpmInputProps) {
  const [draft, setDraft] = useState(() => String(value))
  const [focused, setFocused] = useState(false)

  useEffect(() => {
    if (!focused) setDraft(String(value))
  }, [focused, value])

  const commitDraft = useCallback(() => {
    const parsed = Number(draft)
    if (draft.trim() !== '' && Number.isFinite(parsed)) {
      const clamped = Math.round(clamp(parsed, min, max) * 10) / 10
      setDraft(String(clamped))
      onCommit(clamped !== value ? clamped : null)
    } else {
      setDraft(String(value))
      onCommit(null)
    }
  }, [draft, max, min, onCommit, value])

  return (
    <label className="mix-bpm-pill">
      <span className="mix-stepper-label">{label}</span>
      <input
        type="number"
        className="mix-bpm-input"
        min={min}
        max={max}
        step={0.5}
        value={draft}
        disabled={disabled}
        aria-label={ariaLabel}
        onFocus={() => setFocused(true)}
        onChange={(event) => {
          const raw = event.target.value
          setDraft(raw)
          const next = Number(raw)
          if (raw.trim() !== '' && Number.isFinite(next) && next >= min && next <= max) {
            onChangeValid(next)
          }
        }}
        onKeyDown={(event) => {
          if (event.key === 'Enter') {
            event.preventDefault()
            commitDraft()
          }
        }}
        onBlur={() => {
          setFocused(false)
          commitDraft()
        }}
      />
    </label>
  )
})

export interface MixSidebarShellProps {
  title: string
  reanalyzeTitle: string
  findButtonLabel: string
  emptyMessage: string
  hasCandidates: boolean
  hasTrackB: boolean
  analyzing: boolean
  rendering: boolean
  progress: number
  progressStage: AnalysisStageKey | ''
  bpmA: number | null
  bpmB: number | null
  keyA: MusicalKey | null
  keyB: MusicalKey | null
  camelotDistance: number | null
  recommendedShiftB?: number
  onAnalyze: () => void
  onCancelAnalysis: () => void
  children: React.ReactNode
}

export const MixSidebarShell = memo(function MixSidebarShell({
  title,
  reanalyzeTitle,
  findButtonLabel,
  emptyMessage,
  hasCandidates,
  hasTrackB,
  analyzing,
  rendering,
  progress,
  progressStage,
  bpmA,
  bpmB,
  keyA,
  keyB,
  camelotDistance,
  recommendedShiftB = 0,
  onAnalyze,
  onCancelAnalysis,
  children,
}: MixSidebarShellProps) {
  const { t } = useI18n()
  const progressPct = Math.round(clamp(progress, 0, 1) * 100)
  const translatedStage = translateAnalysisStage(progressStage, t) || t.sidebarAnalyzingFallback

  return (
    <aside className="workspace-sidebar">
      <section className="panel sidebar-panel" aria-label={title}>
        <div className="panel-header sidebar-header">
          <h2 className="panel-title">{title}</h2>
          {hasCandidates && !analyzing && (
            <button
              type="button"
              className="btn btn--ghost btn--icon sidebar-refresh-btn"
              onClick={onAnalyze}
              disabled={!hasTrackB || rendering}
              title={reanalyzeTitle}
              aria-label={reanalyzeTitle}
            >
              <RefreshCw size={13} strokeWidth={1.9} aria-hidden="true" />
            </button>
          )}
        </div>

        <TrackCompatHeader
          bpmA={bpmA}
          bpmB={bpmB}
          keyA={keyA}
          keyB={keyB}
          camelotDistance={camelotDistance}
          recommendedShiftB={recommendedShiftB}
        />

        <div className="sidebar-action">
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
          ) : !hasCandidates ? (
            <button
              type="button"
              className="btn btn--primary sidebar-action-btn"
              disabled={!hasTrackB || rendering}
              onClick={onAnalyze}
            >
              <AudioWaveform size={14} strokeWidth={1.9} aria-hidden="true" />
              <span>{findButtonLabel}</span>
            </button>
          ) : null}
        </div>

        {!hasCandidates ? (
          <div className="sidebar-empty">
            <p>{emptyMessage}</p>
          </div>
        ) : (
          <ul className="candidate-list">{children}</ul>
        )}
      </section>
    </aside>
  )
})
