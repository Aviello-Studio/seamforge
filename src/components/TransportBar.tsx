import type React from 'react'
import { useCallback, useEffect, useRef, useState } from 'react'
import {
  Check,
  ChevronUp,
  Download,
  Files,
  Info,
  Loader2,
  Pause,
  Play,
  Repeat,
  Tag,
} from 'lucide-react'
import type { ExportMode, WavFormat } from '../api/types'
import { clamp, formatTime } from '../lib/format'
import { useI18n } from '../lib/i18n'
import { type PlayheadStore, usePlayheadSubscription } from '../lib/playheadStore'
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
  defaultExportMenuOpen?: boolean
  onTogglePlay: () => void
  onAuditionSeam: () => void
  onSeek: (timeSec: number) => void
  onChangeVolume: (volume: number) => void
  onToggleMute: () => void
  onChangeExportMode: (mode: ExportMode) => void
  onChangeExportFormat: (format: WavFormat) => void
  onExport: () => void
}

function nextRadioIndex(key: string, current: number, count: number): number | null {
  if (count <= 0) return null
  if (key === 'ArrowDown' || key === 'ArrowRight') return (current + 1) % count
  if (key === 'ArrowUp' || key === 'ArrowLeft') return (current - 1 + count) % count
  if (key === 'Home') return 0
  if (key === 'End') return count - 1
  return null
}

export function TransportBar({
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
  defaultExportMenuOpen = false,
  onTogglePlay,
  onAuditionSeam,
  onSeek,
  onChangeVolume,
  onToggleMute,
  onChangeExportMode,
  onChangeExportFormat,
  onExport,
}: TransportBarProps) {
  const { t } = useI18n()
  const currentTimeElRef = useRef<HTMLSpanElement | null>(null)
  const scrubberInputRef = useRef<HTMLInputElement | null>(null)
  const exportWrapRef = useRef<HTMLDivElement | null>(null)
  const exportTriggerRef = useRef<HTMLButtonElement | null>(null)
  const modeRadioRefs = useRef<(HTMLButtonElement | null)[]>([])
  const formatRadioRefs = useRef<(HTMLButtonElement | null)[]>([])
  const isScrubbingRef = useRef(false)
  const [exportMenuOpen, setExportMenuOpen] = useState(defaultExportMenuOpen)

  useEffect(() => {
    if (disabled || exporting) {
      setExportMenuOpen(false)
    }
  }, [disabled, exporting])

  useEffect(() => {
    if (!exportMenuOpen) return
    const onPointerDown = (event: PointerEvent) => {
      const container = exportWrapRef.current
      if (container && !container.contains(event.target as Node)) {
        setExportMenuOpen(false)
      }
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault()
        const hadFocusInside = exportWrapRef.current?.contains(document.activeElement) ?? false
        setExportMenuOpen(false)
        if (hadFocusInside) {
          exportTriggerRef.current?.focus()
        }
      }
    }
    window.addEventListener('pointerdown', onPointerDown)
    window.addEventListener('keydown', onKeyDown)
    return () => {
      window.removeEventListener('pointerdown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown)
    }
  }, [exportMenuOpen])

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
  const hasIntro = start > 0.01

  const exportModeOptions: {
    mode: ExportMode
    shortLabel: string
    title: string
    desc: string
    icon: typeof Repeat
    badge: string
    showNoIntroNote?: boolean
  }[] = [
    {
      mode: 'loopOnly',
      shortLabel: t.transportExportModeLoopOnly,
      title: t.transportExportModeLoopOnly,
      desc: t.transportExportModeLoopOnlyDesc,
      icon: Repeat,
      badge: `${t.transportExportLoopTag} · ${formatTime(loopDuration)}`,
    },
    {
      mode: 'taggedWav',
      shortLabel: t.transportExportModeTaggedWavShort,
      title: t.transportExportModeTaggedWav,
      desc: t.transportExportModeTaggedWavDesc,
      icon: Tag,
      badge: hasIntro
        ? `${t.transportExportIntroTag} ${formatTime(start)} → ${t.transportExportLoopTag} ${formatTime(loopDuration)}`
        : `${t.transportExportLoopTag} · ${formatTime(loopDuration)}`,
      showNoIntroNote: !hasIntro,
    },
    {
      mode: 'splitIntroLoop',
      shortLabel: t.transportExportModeSplitShort,
      title: t.transportExportModeSplit,
      desc: t.transportExportModeSplitDesc,
      icon: Files,
      badge: hasIntro ? '-intro.wav  +  -loop.wav' : '-loop.wav',
      showNoIntroNote: !hasIntro,
    },
  ]

  const wavFormatOptions: { format: WavFormat; label: string; hint: string }[] = [
    { format: 'pcm16', label: t.transportWav16Short, hint: t.transportWav16Hint },
    { format: 'pcm24', label: t.transportWav24Short, hint: t.transportWav24Hint },
    { format: 'float32', label: t.transportWav32Short, hint: t.transportWav32Hint },
  ]

  const activeMode = exportModeOptions.find((opt) => opt.mode === exportMode) ?? exportModeOptions[0]
  const activeFormat =
    wavFormatOptions.find((opt) => opt.format === exportFormat) ?? wavFormatOptions[1]
  const ActiveModeIcon = activeMode.icon
  const audioUnavailableDetail =
    audioError && audioError.trim().length > 0
      ? `${t.transportAudioUnavailable}: ${audioError.trim()}`
      : t.transportAudioUnavailable

  const handleModeRadioKeyDown = (index: number, event: React.KeyboardEvent<HTMLButtonElement>) => {
    const nextIdx = nextRadioIndex(event.key, index, exportModeOptions.length)
    if (nextIdx === null) return
    event.preventDefault()
    onChangeExportMode(exportModeOptions[nextIdx].mode)
    modeRadioRefs.current[nextIdx]?.focus()
  }

  const handleFormatRadioKeyDown = (
    index: number,
    event: React.KeyboardEvent<HTMLButtonElement>,
  ) => {
    const nextIdx = nextRadioIndex(event.key, index, wavFormatOptions.length)
    if (nextIdx === null) return
    event.preventDefault()
    onChangeExportFormat(wavFormatOptions[nextIdx].format)
    formatRadioRefs.current[nextIdx]?.focus()
  }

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

        <button
          type="button"
          className="btn btn--ghost transport-seam-btn"
          onClick={onAuditionSeam}
          disabled={disabled || !audioAvailable}
          title={!audioAvailable ? audioUnavailableDetail : t.transportSeamTitle}
        >
          <Repeat size={14} strokeWidth={1.85} aria-hidden="true" />
          <span>{t.transportSeam}</span>
          <kbd className="kbd">S</kbd>
        </button>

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
          className="studio-range transport-range"
          type="range"
          min={start}
          max={safeMax}
          step={0.01}
          defaultValue={initialPos.toFixed(3)}
          disabled={disabled}
          aria-label={t.transportPlaybackPositionAria}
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
            if (currentTimeElRef.current) {
              const rel = clamp(nextPos - start, 0, Math.max(0, loopDuration))
              currentTimeElRef.current.textContent = formatTime(rel)
            }
            onSeek(nextPos)
          }}
        />
        {!audioAvailable ? (
          <div className="transport-status is-warning" title={audioUnavailableDetail}>
            {audioUnavailableDetail}
          </div>
        ) : statusText ? (
          <div className="transport-status" title={statusText}>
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

      <div className="transport-export" ref={exportWrapRef}>
        <div className="export-popover-anchor">
          <button
            ref={exportTriggerRef}
            type="button"
            className={`btn export-options-trigger ${exportMenuOpen ? 'is-open' : ''}`}
            disabled={disabled || exporting}
            aria-label={t.transportExportModeAria}
            title={t.transportExportModeTitle}
            aria-haspopup="dialog"
            aria-expanded={exportMenuOpen}
            aria-controls="export-options-popover"
            onClick={() => setExportMenuOpen((prev) => !prev)}
          >
            <ActiveModeIcon size={13} strokeWidth={1.9} className="export-trigger-icon" aria-hidden="true" />
            <span className="export-trigger-label">{activeMode.shortLabel}</span>
            <span className="export-trigger-sep" aria-hidden="true">·</span>
            <span className="export-trigger-fmt">{activeFormat.label}</span>
            <ChevronUp
              size={13}
              strokeWidth={2}
              className={`export-trigger-chevron ${exportMenuOpen ? 'is-open' : ''}`}
              aria-hidden="true"
            />
          </button>

          {exportMenuOpen && (
            <div
              id="export-options-popover"
              className="export-popover"
              role="dialog"
              aria-label={t.transportExportOptionsAria}
            >
              <div className="export-popover-section">
                <div className="export-popover-heading">{t.transportExportSectionMode}</div>
                <div className="export-mode-list" role="radiogroup" aria-label={t.transportExportModeAria}>
                  {exportModeOptions.map((opt, index) => {
                    const Icon = opt.icon
                    const isSelected = exportMode === opt.mode
                    return (
                      <button
                        key={opt.mode}
                        ref={(el) => {
                          modeRadioRefs.current[index] = el
                        }}
                        type="button"
                        role="radio"
                        tabIndex={isSelected ? 0 : -1}
                        aria-checked={isSelected}
                        className={`export-mode-card ${isSelected ? 'is-selected' : ''}`}
                        onClick={() => onChangeExportMode(opt.mode)}
                        onKeyDown={(event) => handleModeRadioKeyDown(index, event)}
                      >
                        <div className="export-mode-card-head">
                          <span className="export-mode-card-title">
                            <Icon size={13} strokeWidth={1.9} className="export-mode-card-icon" aria-hidden="true" />
                            <span>{opt.title}</span>
                          </span>
                          {isSelected && (
                            <Check size={13} strokeWidth={2.3} className="export-mode-card-check" aria-hidden="true" />
                          )}
                        </div>
                        <p className="export-mode-card-desc">{opt.desc}</p>
                        <div className="export-mode-card-foot">
                          <span className="export-mode-badge">{opt.badge}</span>
                          {opt.showNoIntroNote && (
                            <span className="export-mode-note">
                              <Info size={11} strokeWidth={2} aria-hidden="true" />
                              <span>{t.transportExportNoIntroHint}</span>
                            </span>
                          )}
                        </div>
                      </button>
                    )
                  })}
                </div>
              </div>

              <div className="export-popover-divider" aria-hidden="true" />

              <div className="export-popover-section">
                <div className="export-popover-heading">{t.transportExportSectionQuality}</div>
                <div
                  className="export-quality-toggle"
                  role="radiogroup"
                  aria-label={t.transportWavFormatAria}
                >
                  {wavFormatOptions.map((opt, index) => {
                    const isSelected = exportFormat === opt.format
                    return (
                      <button
                        key={opt.format}
                        ref={(el) => {
                          formatRadioRefs.current[index] = el
                        }}
                        type="button"
                        role="radio"
                        tabIndex={isSelected ? 0 : -1}
                        className={`export-quality-btn ${isSelected ? 'is-active' : ''}`}
                        aria-checked={isSelected}
                        onClick={() => onChangeExportFormat(opt.format)}
                        onKeyDown={(event) => handleFormatRadioKeyDown(index, event)}
                      >
                        {opt.label}
                      </button>
                    )
                  })}
                </div>
                <p className="export-quality-hint">{activeFormat.hint}</p>
              </div>
            </div>
          )}
        </div>

        <button
          type="button"
          className="btn btn--primary transport-export-btn"
          onClick={() => {
            setExportMenuOpen(false)
            onExport()
          }}
          disabled={disabled || exporting}
          title={t.transportExportTitle}
        >
          {exporting ? (
            <Loader2 size={14} strokeWidth={2} className="is-spinning" aria-hidden="true" />
          ) : (
            <Download size={14} strokeWidth={2} aria-hidden="true" />
          )}
          <span>{exporting ? t.transportExporting : t.transportExport}</span>
        </button>
      </div>
    </footer>
  )
}
