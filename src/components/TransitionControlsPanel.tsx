import { memo } from 'react'
import { Minus, Plus } from 'lucide-react'
import type { TransitionConfig, TransitionStyle } from '../api/types'
import { formatTime } from '../lib/format'
import { useI18n } from '../lib/i18n'
import { MixStepper } from './MixSidebarShell'

const OVERLAP_BAR_OPTIONS = [2, 4, 8, 16] as const

export interface TransitionControlsPanelProps {
  config: TransitionConfig
  exitASec: number | null
  entryBSec: number | null
  pitchShiftB: number
  disabled: boolean
  cueDisabled?: boolean
  onChangeStyle: (style: TransitionStyle) => void
  onChangeOverlapBars: (bars: number) => void
  onNudgeExitABar: (deltaBars: -1 | 1) => void
  onNudgeEntryBBar: (deltaBars: -1 | 1) => void
  onToggleKeyMatch: () => void
  onToggleTempoRamp: () => void
  onChangePitchB: (pitch: number) => void
}

export const TransitionControlsPanel = memo(function TransitionControlsPanel({
  config,
  exitASec,
  entryBSec,
  pitchShiftB,
  disabled,
  cueDisabled = false,
  onChangeStyle,
  onChangeOverlapBars,
  onNudgeExitABar,
  onNudgeEntryBBar,
  onToggleKeyMatch,
  onToggleTempoRamp,
  onChangePitchB,
}: TransitionControlsPanelProps) {
  const { t } = useI18n()
  const styleOptions: { style: TransitionStyle; label: string; title: string }[] = [
    { style: 'eqBassSwap', label: t.transitionStyleBassSwap, title: t.transitionStyleBassSwapTitle },
    { style: 'smoothCrossfade', label: t.transitionStyleSmooth, title: t.transitionStyleSmoothTitle },
    { style: 'filterSweep', label: t.transitionStyleFilter, title: t.transitionStyleFilterTitle },
    { style: 'echoOut', label: t.transitionStyleEcho, title: t.transitionStyleEchoTitle },
  ]
  const pitchText = `${pitchShiftB > 0 ? `+${pitchShiftB}` : pitchShiftB} ${t.unitSemitones}`
  const cueNudgeDisabled = disabled || cueDisabled || exitASec === null || entryBSec === null

  return (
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
              title={opt.title}
              disabled={disabled}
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
          className="mix-seg-group mix-seg-group--4 mix-bars-group"
          role="group"
          aria-label={t.transitionBarsAria}
        >
          {OVERLAP_BAR_OPTIONS.map((bars) => (
            <button
              key={bars}
              type="button"
              className={`mix-seg-btn ${config.overlapBars === bars ? 'is-active' : ''}`}
              aria-pressed={config.overlapBars === bars}
              disabled={disabled}
              onClick={() => onChangeOverlapBars(bars)}
            >
              {bars}
            </button>
          ))}
        </div>
      </div>

      <div className="mix-cue-row">
        <div
          className="mix-cue-pill"
          role="group"
          aria-label={t.transitionCueOutAria}
          title={t.transitionCueBarStepTitle}
        >
          <span className="mix-cue-dot mix-cue-dot--a" aria-hidden="true" />
          <span className="mix-cue-label">{t.transitionExitLabel}</span>
          <button
            type="button"
            className="mix-step-btn"
            disabled={cueNudgeDisabled}
            aria-label={`${t.transitionExitLabel} -1`}
            title={t.transitionCueBarStepTitle}
            onClick={() => onNudgeExitABar(-1)}
          >
            <Minus size={10} strokeWidth={2} aria-hidden="true" />
          </button>
          <span className="mix-cue-val">
            {exitASec !== null ? formatTime(exitASec) : '—'}
          </span>
          <button
            type="button"
            className="mix-step-btn"
            disabled={cueNudgeDisabled}
            aria-label={`${t.transitionExitLabel} +1`}
            title={t.transitionCueBarStepTitle}
            onClick={() => onNudgeExitABar(1)}
          >
            <Plus size={10} strokeWidth={2} aria-hidden="true" />
          </button>
        </div>

        <div
          className="mix-cue-pill"
          role="group"
          aria-label={t.transitionCueInAria}
          title={t.transitionCueBarStepTitle}
        >
          <span className="mix-cue-dot mix-cue-dot--b" aria-hidden="true" />
          <span className="mix-cue-label">{t.transitionEntryLabel}</span>
          <button
            type="button"
            className="mix-step-btn"
            disabled={cueNudgeDisabled}
            aria-label={`${t.transitionEntryLabel} -1`}
            title={t.transitionCueBarStepTitle}
            onClick={() => onNudgeEntryBBar(-1)}
          >
            <Minus size={10} strokeWidth={2} aria-hidden="true" />
          </button>
          <span className="mix-cue-val">
            {entryBSec !== null ? formatTime(entryBSec) : '—'}
          </span>
          <button
            type="button"
            className="mix-step-btn"
            disabled={cueNudgeDisabled}
            aria-label={`${t.transitionEntryLabel} +1`}
            title={t.transitionCueBarStepTitle}
            onClick={() => onNudgeEntryBBar(1)}
          >
            <Plus size={10} strokeWidth={2} aria-hidden="true" />
          </button>
        </div>
      </div>

      <div className="mix-control-row">
        <div className="mix-toggle-pair">
          <button
            type="button"
            className={`mix-pill-toggle ${config.enableKeyMatch ? 'is-active' : ''}`}
            aria-pressed={config.enableKeyMatch}
            disabled={disabled}
            title={t.transitionKeyMatchTitle}
            onClick={onToggleKeyMatch}
          >
            {t.transitionKeyMatch}
          </button>
          <button
            type="button"
            className={`mix-pill-toggle ${config.enableTempoRamp ? 'is-active' : ''}`}
            aria-pressed={config.enableTempoRamp}
            disabled={disabled}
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
          disabled={disabled}
          onChange={onChangePitchB}
        />
      </div>
    </div>
  )
})
