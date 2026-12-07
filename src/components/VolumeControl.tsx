import type React from 'react'
import { Volume1, Volume2, VolumeX } from 'lucide-react'
import { useI18n } from '../lib/i18n'

export interface VolumeControlProps {
  className: string
  sliderClassName: string
  regionAriaLabel: string
  sliderAriaLabel: string
  sliderTitle?: string
  disabled?: boolean
  volume: number
  muted: boolean
  onChangeVolume: (volume: number) => void
  onToggleMute: () => void
}

export function VolumeControl({
  className,
  sliderClassName,
  regionAriaLabel,
  sliderAriaLabel,
  sliderTitle,
  disabled,
  volume,
  muted,
  onChangeVolume,
  onToggleMute,
}: VolumeControlProps) {
  const { t } = useI18n()
  const isSilent = muted || volume === 0
  const effectiveVolume = muted ? 0 : volume
  const volumePct = Math.round(effectiveVolume * 100)
  const resolvedSliderTitle = sliderTitle ? `${sliderTitle} · ${volumePct}%` : `${volumePct}%`

  return (
    <div className={className} aria-label={regionAriaLabel}>
      <button
        type="button"
        className={`btn btn--ghost btn--icon transport-volume-btn ${isSilent ? 'is-muted' : ''}`}
        onClick={onToggleMute}
        disabled={disabled}
        aria-label={isSilent ? t.transportUnmuteAria : t.transportMuteAria}
        title={isSilent ? t.transportUnmuteTitle : t.transportMuteTitle}
      >
        {muted || volume <= 0.001 ? (
          <VolumeX size={15} strokeWidth={1.85} aria-hidden="true" />
        ) : volume < 0.5 ? (
          <Volume1 size={15} strokeWidth={1.85} aria-hidden="true" />
        ) : (
          <Volume2 size={15} strokeWidth={1.85} aria-hidden="true" />
        )}
      </button>
      <input
        className={`studio-range ${sliderClassName}`}
        type="range"
        min={0}
        max={1}
        step={0.01}
        value={effectiveVolume}
        disabled={disabled}
        aria-label={sliderAriaLabel}
        aria-valuetext={`${volumePct}%`}
        title={resolvedSliderTitle}
        style={{ '--range-progress': `${volumePct}%` } as React.CSSProperties}
        onChange={(event) => onChangeVolume(Number(event.target.value))}
      />
    </div>
  )
}
