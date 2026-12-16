import type React from 'react'
import { memo, useCallback, useRef } from 'react'
import { Pause, Play, Repeat } from 'lucide-react'
import type { ExportMode, WavFormat } from '../api/types'
import { clamp, formatTime } from '../lib/format'
import { useI18n } from '../lib/i18n'
import { type PlayheadStore, usePlayheadSubscription } from '../lib/playheadStore'
import { ExportControls } from './ExportControls'
import { VolumeControl } from './VolumeControl'

export interface TransportBarProps {
  isPlaying: boolean
  audioAvailable: boolean
  audioError?: string | null
  playheadStore: PlayheadStore
  start: number
  end: number
  loopDuration: number
  volume: number
  muted: boolean
  exportMode: ExportMode
  exportFormat: WavFormat
  exporting: boolean
  disabled: boolean
  statusText: string
  auditionLabel?: string
  auditionTitle?: string
  showAuditionButton?: boolean
  defaultExportMenuOpen?: boolean
  onTogglePlay: () => void
  onAuditionSeam: () => void
  onSeek: (timeSec: number) => void
  onChangeVolume: (volume: number) => void
  onToggleMute: () => void
  onChangeExportMode: (mode: ExportMode) => void
  onChangeExportFormat: (format: WavFormat) => void
  onExport: () => void
  onExportMenuOpenChange?: (open: boolean) => void
}

export const TransportBar = memo(function TransportBar({
  isPlaying,
  audioAvailable,
  audioError = null,
  playheadStore,
  start,
  end,
  loopDuration,
  volume,
  muted,
  exportMode,
  exportFormat,
  exporting,
  disabled,
  statusText,
  auditionLabel,
  auditionTitle,
  showAuditionButton = true,
  defaultExportMenuOpen = false,
  onTogglePlay,
  onAuditionSeam,
  onSeek,
  onChangeVolume,
  onToggleMute,
  onChangeExportMode,
  onChangeExportFormat,
  onExport,
  onExportMenuOpenChange,
}: TransportBarProps) {
  const { t } = useI18n()
  const currentTimeElRef = useRef<HTMLSpanElement | null>(null)
  const scrubberInputRef = useRef<HTMLInputElement | null>(null)
  const isScrubbingRef = useRef(false)

  const syncDomFromPlayhead = useCallback(() => {
    const safeEnd = Math.max(start + 0.01, end)
    const maxOffset = Math.max(0, loopDuration)
    const snap = playheadStore.get()
    const pos = clamp(snap.positionSec, start, safeEnd)
    const offset = clamp(snap.loopOffsetSec, 0, maxOffset)

    if (currentTimeElRef.current) {
      currentTimeElRef.current.textContent = formatTime(offset)
    }
    if (scrubberInputRef.current && !isScrubbingRef.current) {
      scrubberInputRef.current.value = pos.toFixed(3)
      scrubberInputRef.current.setAttribute('aria-valuetext', formatTime(offset))
      const span = Math.max(0.001, safeEnd - start)
      const pct = clamp(((pos - start) / span) * 100, 0, 100)
      scrubberInputRef.current.style.setProperty('--range-progress', `${pct.toFixed(1)}%`)
    }
  }, [end, loopDuration, playheadStore, start])

  usePlayheadSubscription(playheadStore, syncDomFromPlayhead)

  const safeMax = Math.max(start + 0.01, end)
  const initialSnap = playheadStore.get()
  const initialPos = clamp(initialSnap.positionSec, start, safeMax)
  const initialRel = clamp(initialSnap.loopOffsetSec, 0, Math.max(0, loopDuration))
  const initialScrubPct = clamp(((initialPos - start) / Math.max(0.001, safeMax - start)) * 100, 0, 100)
  const audioUnavailableDetail =
    audioError && audioError.trim().length > 0
      ? `${t.transportAudioUnavailable}: ${audioError.trim()}`
      : t.transportAudioUnavailable

  return (
    <footer className="transport-bar" aria-label={t.transportRegionAria}>
      <div className="transport-controls">
        <button
          type="button"
          className={`btn transport-play-btn ${isPlaying ? 'is-playing' : ''}`}
          onClick={onTogglePlay}
          disabled={disabled || !audioAvailable}
          title={!audioAvailable ? audioUnavailableDetail : t.transportPlayTitle}
        >
          {isPlaying ? (
            <Pause size={14} strokeWidth={2} aria-hidden="true" />
          ) : (
            <Play size={14} strokeWidth={2} aria-hidden="true" />
          )}
          <span>{isPlaying ? t.transportPause : t.transportPlay}</span>
          <kbd className="kbd">Space</kbd>
        </button>

        {showAuditionButton && (
          <button
            type="button"
            className="btn btn--ghost transport-seam-btn"
            onClick={onAuditionSeam}
            disabled={disabled || !audioAvailable}
            title={!audioAvailable ? audioUnavailableDetail : (auditionTitle ?? t.transportSeamTitle)}
          >
            <Repeat size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>{auditionLabel ?? t.transportSeam}</span>
            <kbd className="kbd">S</kbd>
          </button>
        )}

        <div className="transport-time" aria-label={t.transportLoopPositionAria}>
          <span ref={currentTimeElRef} className="transport-time-current">
            {formatTime(initialRel)}
          </span>
          <span className="transport-time-sep" aria-hidden="true">
            /
          </span>
          <span className="transport-time-total">{formatTime(loopDuration)}</span>
        </div>
      </div>

      <div className="transport-scrubber">
        <input
          ref={scrubberInputRef}
          className="studio-range"
          type="range"
          min={start}
          max={safeMax}
          step={0.01}
          defaultValue={initialPos.toFixed(3)}
          disabled={disabled}
          aria-label={t.transportPlaybackPositionAria}
          aria-valuetext={formatTime(initialRel)}
          style={{ '--range-progress': `${initialScrubPct.toFixed(1)}%` } as React.CSSProperties}
          onPointerDown={() => {
            isScrubbingRef.current = true
          }}
          onPointerUp={() => {
            isScrubbingRef.current = false
          }}
          onPointerCancel={() => {
            isScrubbingRef.current = false
          }}
          onBlur={() => {
            isScrubbingRef.current = false
          }}
          onChange={(event) => {
            const nextPos = Number(event.target.value)
            const pct = clamp(((nextPos - start) / Math.max(0.001, safeMax - start)) * 100, 0, 100)
            event.currentTarget.style.setProperty('--range-progress', `${pct.toFixed(1)}%`)
            const rel = clamp(nextPos - start, 0, Math.max(0, loopDuration))
            const formattedRel = formatTime(rel)
            event.currentTarget.setAttribute('aria-valuetext', formattedRel)
            if (currentTimeElRef.current) {
              currentTimeElRef.current.textContent = formattedRel
            }
            onSeek(nextPos)
          }}
        />
        {!audioAvailable ? (
          <div
            className="transport-status is-warning"
            role="status"
            aria-live="polite"
            aria-atomic="true"
            title={audioUnavailableDetail}
          >
            {audioUnavailableDetail}
          </div>
        ) : statusText ? (
          <div
            className="transport-status"
            role="status"
            aria-live="polite"
            aria-atomic="true"
            title={statusText}
          >
            {statusText}
          </div>
        ) : null}
      </div>

      <VolumeControl
        className="transport-volume"
        sliderClassName="transport-volume-slider"
        regionAriaLabel={t.transportVolumeRegionAria}
        sliderAriaLabel={t.transportVolumeSliderAria}
        sliderTitle={t.transportVolumeSliderTitle}
        disabled={!audioAvailable}
        volume={volume}
        muted={muted}
        onChangeVolume={onChangeVolume}
        onToggleMute={onToggleMute}
      />

      <ExportControls
        start={start}
        loopDuration={loopDuration}
        exportMode={exportMode}
        exportFormat={exportFormat}
        exporting={exporting}
        disabled={disabled}
        defaultExportMenuOpen={defaultExportMenuOpen}
        onChangeExportMode={onChangeExportMode}
        onChangeExportFormat={onChangeExportFormat}
        onExport={onExport}
        onExportMenuOpenChange={onExportMenuOpenChange}
      />
    </footer>
  )
})
