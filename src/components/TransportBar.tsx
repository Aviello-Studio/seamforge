import type React from 'react'
import { useEffect, useRef, useState } from 'react'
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
  Volume1,
  Volume2,
  VolumeX,
} from 'lucide-react'
import type { ExportMode, WavFormat } from '../api/types'
import { clamp, formatTime } from '../lib/format'
import { useI18n } from '../lib/i18n'

export interface TransportBarProps {
  isPlaying: boolean
  audioAvailable: boolean
  playheadRef: React.MutableRefObject<number>
  loopOffsetRef: React.MutableRefObject<number>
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

export function TransportBar({
  isPlaying,
  audioAvailable,
  playheadRef,
  loopOffsetRef,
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
  const isScrubbingRef = useRef(false)
  const lastSyncedPosRef = useRef<number>(Number.NaN)
  const lastSyncedOffsetRef = useRef<number>(Number.NaN)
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
        setExportMenuOpen(false)
      }
    }
    window.addEventListener('pointerdown', onPointerDown)
    window.addEventListener('keydown', onKeyDown)
    return () => {
      window.removeEventListener('pointerdown', onPointerDown)
      window.removeEventListener('keydown', onKeyDown)
    }
  }, [exportMenuOpen])

  useEffect(() => {
    const syncDomFromPlayhead = () => {
      const safeEnd = Math.max(start + 0.01, end)
      const pos = clamp(playheadRef.current, start, safeEnd)
      const offset = clamp(loopOffsetRef.current, 0, Math.max(0, loopDuration))
      lastSyncedPosRef.current = pos
      lastSyncedOffsetRef.current = offset

      if (currentTimeElRef.current) {
        currentTimeElRef.current.textContent = formatTime(offset)
      }
      if (scrubberInputRef.current && !isScrubbingRef.current) {
        scrubberInputRef.current.value = pos.toFixed(3)
      }
    }

    syncDomFromPlayhead()
    if (isPlaying) {
      let frameId = 0
      const tick = () => {
        syncDomFromPlayhead()
        frameId = window.requestAnimationFrame(tick)
      }
      frameId = window.requestAnimationFrame(tick)
      return () => window.cancelAnimationFrame(frameId)
    }

    const intervalId = window.setInterval(() => {
      const safeEnd = Math.max(start + 0.01, end)
      const pos = clamp(playheadRef.current, start, safeEnd)
      const offset = clamp(loopOffsetRef.current, 0, Math.max(0, loopDuration))
      if (
        Math.abs(pos - lastSyncedPosRef.current) > 0.0005 ||
        Math.abs(offset - lastSyncedOffsetRef.current) > 0.0005
      ) {
        syncDomFromPlayhead()
      }
    }, 60)
    return () => window.clearInterval(intervalId)
  }, [end, isPlaying, loopDuration, loopOffsetRef, playheadRef, start])

  const safeMax = Math.max(start + 0.01, end)
  const initialPos = clamp(playheadRef.current, start, safeMax)
  const initialRel = clamp(loopOffsetRef.current, 0, Math.max(0, loopDuration))
  const hasIntro = start > 0.01

  const modeShortLabel =
    exportMode === 'loopOnly'
      ? t.transportExportModeLoopOnly
      : exportMode === 'taggedWav'
        ? t.transportExportModeTaggedWavShort
        : t.transportExportModeSplitShort

  const formatShortLabel =
    exportFormat === 'pcm16'
      ? t.transportWav16Short
      : exportFormat === 'pcm24'
        ? t.transportWav24Short
        : t.transportWav32Short

  const activeFormatHint =
    exportFormat === 'pcm16'
      ? t.transportWav16Hint
      : exportFormat === 'pcm24'
        ? t.transportWav24Hint
        : t.transportWav32Hint

  const exportModeOptions: {
    mode: ExportMode
    title: string
    desc: string
    icon: typeof Repeat
    badge: string
    showNoIntroNote?: boolean
  }[] = [
    {
      mode: 'loopOnly',
      title: t.transportExportModeLoopOnly,
      desc: t.transportExportModeLoopOnlyDesc,
      icon: Repeat,
      badge: `${t.transportExportLoopTag} · ${formatTime(loopDuration)}`,
    },
    {
      mode: 'taggedWav',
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
      title: t.transportExportModeSplit,
      desc: t.transportExportModeSplitDesc,
      icon: Files,
      badge: hasIntro ? '-intro.wav  +  -loop.wav' : '-loop.wav',
      showNoIntroNote: !hasIntro,
    },
  ]

  const ActiveModeIcon =
    exportMode === 'loopOnly' ? Repeat : exportMode === 'taggedWav' ? Tag : Files

  const wavFormatOptions: { format: WavFormat; label: string }[] = [
    { format: 'pcm16', label: t.transportWav16Short },
    { format: 'pcm24', label: t.transportWav24Short },
    { format: 'float32', label: t.transportWav32Short },
  ]

  return (
    <footer className="transport-bar" aria-label={t.transportRegionAria}>
      <div className="transport-controls">
        <button
          type="button"
          className={`btn btn--secondary transport-play-btn ${isPlaying ? 'is-playing' : ''}`}
          onClick={onTogglePlay}
          disabled={disabled || !audioAvailable}
          title={!audioAvailable ? t.transportAudioUnavailable : t.transportPlayTitle}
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
          title={t.transportSeamTitle}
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
            if (currentTimeElRef.current) {
              const rel = clamp(nextPos - start, 0, Math.max(0, loopDuration))
              currentTimeElRef.current.textContent = formatTime(rel)
            }
            onSeek(nextPos)
          }}
        />
        {!audioAvailable ? (
          <div className="transport-status is-warning" title={t.transportAudioUnavailable}>
            {t.transportAudioUnavailable}
          </div>
        ) : statusText ? (
          <div className="transport-status" title={statusText}>
            {statusText}
          </div>
        ) : null}
      </div>

      <div className="transport-volume" aria-label={t.transportVolumeRegionAria}>
        <button
          type="button"
          className={`btn btn--ghost btn--icon transport-volume-btn ${muted || volume === 0 ? 'is-muted' : ''}`}
          onClick={onToggleMute}
          disabled={!audioAvailable}
          aria-label={muted || volume === 0 ? t.transportUnmuteAria : t.transportMuteAria}
          title={muted || volume === 0 ? t.transportUnmuteTitle : t.transportMuteTitle}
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
          className="studio-range transport-volume-slider"
          type="range"
          min={0}
          max={1}
          step={0.01}
          value={muted ? 0 : volume}
          disabled={!audioAvailable}
          aria-label={t.transportVolumeSliderAria}
          title={t.transportVolumeSliderTitle}
          onChange={(event) => onChangeVolume(Number(event.target.value))}
        />
        <span className="transport-volume-value">{Math.round((muted ? 0 : volume) * 100)}%</span>
      </div>

      <div className="transport-export" ref={exportWrapRef}>
        <div className="export-popover-anchor">
          <button
            type="button"
            className={`btn btn--secondary export-options-trigger ${exportMenuOpen ? 'is-open' : ''}`}
            disabled={disabled || exporting}
            aria-label={t.transportExportModeAria}
            title={t.transportExportModeTitle}
            aria-haspopup="dialog"
            aria-expanded={exportMenuOpen}
            aria-controls="export-options-popover"
            onClick={() => setExportMenuOpen((prev) => !prev)}
          >
            <ActiveModeIcon size={13} strokeWidth={1.9} className="export-trigger-icon" aria-hidden="true" />
            <span className="export-trigger-label">{modeShortLabel}</span>
            <span className="export-trigger-sep" aria-hidden="true">·</span>
            <span className="export-trigger-fmt">{formatShortLabel}</span>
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
                  {exportModeOptions.map((opt) => {
                    const Icon = opt.icon
                    const isSelected = exportMode === opt.mode
                    return (
                      <button
                        key={opt.mode}
                        type="button"
                        role="radio"
                        aria-checked={isSelected}
                        className={`export-mode-card ${isSelected ? 'is-selected' : ''}`}
                        onClick={() => onChangeExportMode(opt.mode)}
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
                <div className="export-quality-toggle" role="group" aria-label={t.transportWavFormatAria}>
                  {wavFormatOptions.map((opt) => (
                    <button
                      key={opt.format}
                      type="button"
                      className={`export-quality-btn ${exportFormat === opt.format ? 'is-active' : ''}`}
                      aria-pressed={exportFormat === opt.format}
                      onClick={() => onChangeExportFormat(opt.format)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
                <p className="export-quality-hint">{activeFormatHint}</p>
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
