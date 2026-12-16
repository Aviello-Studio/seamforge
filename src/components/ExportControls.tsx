import type React from 'react'
import { useEffect, useRef, useState } from 'react'
import {
  Check,
  ChevronUp,
  Download,
  Files,
  Info,
  Loader2,
  Repeat,
  Tag,
} from 'lucide-react'
import type { ExportMode, WavFormat } from '../api/types'
import { formatTime } from '../lib/format'
import { useI18n } from '../lib/i18n'

export interface ExportControlsProps {
  start: number
  loopDuration: number
  exportMode: ExportMode
  exportFormat: WavFormat
  exporting: boolean
  disabled: boolean
  defaultExportMenuOpen?: boolean
  onChangeExportMode: (mode: ExportMode) => void
  onChangeExportFormat: (format: WavFormat) => void
  onExport: () => void
  onExportMenuOpenChange?: (open: boolean) => void
}

function nextRadioIndex(key: string, current: number, count: number): number | null {
  if (count <= 0) return null
  if (key === 'ArrowDown' || key === 'ArrowRight') return (current + 1) % count
  if (key === 'ArrowUp' || key === 'ArrowLeft') return (current - 1 + count) % count
  if (key === 'Home') return 0
  if (key === 'End') return count - 1
  return null
}

export function ExportControls({
  start,
  loopDuration,
  exportMode,
  exportFormat,
  exporting,
  disabled,
  defaultExportMenuOpen = false,
  onChangeExportMode,
  onChangeExportFormat,
  onExport,
  onExportMenuOpenChange,
}: ExportControlsProps) {
  const { t } = useI18n()
  const exportWrapRef = useRef<HTMLDivElement | null>(null)
  const exportTriggerRef = useRef<HTMLButtonElement | null>(null)
  const modeRadioRefs = useRef<(HTMLButtonElement | null)[]>([])
  const formatRadioRefs = useRef<(HTMLButtonElement | null)[]>([])
  const popoverRef = useRef<HTMLDivElement | null>(null)
  const [exportMenuOpen, setExportMenuOpen] = useState(defaultExportMenuOpen)
  const exportModeRef = useRef(exportMode)
  exportModeRef.current = exportMode

  useEffect(() => {
    onExportMenuOpenChange?.(exportMenuOpen)
  }, [exportMenuOpen, onExportMenuOpenChange])

  useEffect(() => {
    return () => {
      onExportMenuOpenChange?.(false)
    }
  }, [onExportMenuOpenChange])

  useEffect(() => {
    if (disabled || exporting) {
      setExportMenuOpen(false)
    }
  }, [disabled, exporting])

  useEffect(() => {
    if (!exportMenuOpen) return
    const selectedModeIdx =
      exportModeRef.current === 'taggedWav' ? 1 : exportModeRef.current === 'splitIntroLoop' ? 2 : 0
    const initialTarget = modeRadioRefs.current[selectedModeIdx] ?? popoverRef.current
    initialTarget?.focus()

    const onPointerDown = (event: PointerEvent) => {
      const container = exportWrapRef.current
      if (container && (!(event.target instanceof Node) || !container.contains(event.target))) {
        setExportMenuOpen(false)
      }
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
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

  const handleContainerBlur = (event: React.FocusEvent<HTMLDivElement>) => {
    if (!exportMenuOpen) return
    const container = exportWrapRef.current
    if (
      container &&
      event.relatedTarget instanceof Node &&
      !container.contains(event.relatedTarget)
    ) {
      setExportMenuOpen(false)
    }
  }

  return (
    <div className="transport-export" ref={exportWrapRef} onBlur={handleContainerBlur}>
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
            ref={popoverRef}
            id="export-options-popover"
            className="export-popover"
            role="dialog"
            aria-label={t.transportExportOptionsAria}
            tabIndex={-1}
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
  )
}
