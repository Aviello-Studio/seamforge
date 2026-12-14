import type React from 'react'
import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react'
import { Pause, Play, Scissors, X } from 'lucide-react'
import type { AudioSummary } from '../api/types'
import { prepareCanvas2d } from '../lib/canvas'
import { isTextEditableTarget, useElementSize, useModalFocusTrap } from '../lib/dom'
import { clamp, formatTime, formatTimeDetailed } from '../lib/format'
import { formatChannelLabel, formatSampleRateLocalized, useI18n } from '../lib/i18n'
import { type PlayheadStore, usePlayheadSubscription } from '../lib/playheadStore'
import { drawTrimWaveBase, drawTrimWaveOverlay, TRIM_PAD_X } from '../lib/trimWaveDraw'
import { VolumeControl } from './VolumeControl'

export interface TrimModalProps {
  pending: AudioSummary
  isPlaying: boolean
  playheadStore: PlayheadStore
  volume: number
  muted: boolean
  shortcutsDisabled?: boolean
  onChangeVolume: (volume: number) => void
  onToggleMute: () => void
  onPlayPreview: (startSec: number, endSec: number, fromSec?: number) => void
  onPausePreview: () => void
  onSeekPreview: (positionSec: number) => void
  onCancel: () => void
  onConfirm: (startSec: number, endSec: number) => void
}

const HANDLE_HIT_PX = 12

type TrimDragMode = 'start' | 'end' | 'seek' | null

export function TrimModal({
  pending,
  isPlaying,
  playheadStore,
  volume,
  muted,
  shortcutsDisabled = false,
  onChangeVolume,
  onToggleMute,
  onPlayPreview,
  onPausePreview,
  onSeekPreview,
  onCancel,
  onConfirm,
}: TrimModalProps) {
  const { locale, t } = useI18n()
  const totalDuration = Math.max(0.001, pending.duration)
  const minGap = Math.min(0.2, totalDuration * 0.5)

  const [trimStart, setTrimStart] = useState(0)
  const [trimEnd, setTrimEnd] = useState(pending.duration)
  const [cursor, setCursor] = useState<string>('crosshair')

  const modalRef = useRef<HTMLDivElement | null>(null)
  const applyButtonRef = useRef<HTMLButtonElement | null>(null)
  const wrapRef = useRef<HTMLDivElement | null>(null)
  const baseCanvasRef = useRef<HTMLCanvasElement | null>(null)
  const overlayCanvasRef = useRef<HTMLCanvasElement | null>(null)
  const dragRef = useRef<{ mode: TrimDragMode; pointerId: number } | null>(null)
  const size = useElementSize(wrapRef)

  useModalFocusTrap(modalRef, {
    initialFocusRef: applyButtonRef,
    active: !shortcutsDisabled,
  })

  useEffect(() => {
    setTrimStart(0)
    setTrimEnd(pending.duration)
  }, [pending])

  const togglePreviewPlayback = useCallback(() => {
    if (isPlaying) {
      onPausePreview()
    } else {
      const cur = playheadStore.get().positionSec
      const resumeFrom = cur >= trimStart && cur < trimEnd - 0.05 ? cur : trimStart
      onPlayPreview(trimStart, trimEnd, resumeFrom)
    }
  }, [isPlaying, onPausePreview, onPlayPreview, playheadStore, trimEnd, trimStart])

  const handleKeyDown = useEffectEvent((event: KeyboardEvent) => {
    const target = event.target as HTMLElement | null
    const isTextEditable = isTextEditableTarget(target)

    if (event.code === 'Escape') {
      event.preventDefault()
      onCancel()
      return
    }

    if (event.code === 'Space' && !event.ctrlKey && !event.metaKey && !event.altKey) {
      if (isTextEditable) return
      event.preventDefault()
      event.stopPropagation()
      if (!event.repeat) {
        togglePreviewPlayback()
      }
      return
    }

    if (
      event.code === 'KeyM' &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.repeat
    ) {
      if (isTextEditable || target?.tagName === 'SELECT') return
      event.preventDefault()
      onToggleMute()
      return
    }

    if (event.code === 'Enter') {
      if (target?.matches('button, input[type="button"], input[type="submit"], select, textarea')) {
        return
      }
      event.preventDefault()
      if (!event.repeat) {
        onConfirm(trimStart, trimEnd)
      }
    }
  })

  useEffect(() => {
    if (shortcutsDisabled) return
    // Capture phase intercepts Space before a focused button consumes it.
    window.addEventListener('keydown', handleKeyDown, true)
    return () => window.removeEventListener('keydown', handleKeyDown, true)
  }, [shortcutsDisabled])

  const timeToX = useCallback(
    (timeSec: number, widthOverride?: number) => {
      const w = widthOverride && widthOverride > 0 ? widthOverride : size.width
      if (w <= 0) return TRIM_PAD_X
      const pw = Math.max(1, w - TRIM_PAD_X * 2)
      return TRIM_PAD_X + (clamp(timeSec, 0, totalDuration) / totalDuration) * pw
    },
    [size.width, totalDuration],
  )

  const xToTime = useCallback(
    (px: number, widthOverride?: number) => {
      const w = widthOverride && widthOverride > 0 ? widthOverride : size.width
      if (w <= 0) return 0
      const pw = Math.max(1, w - TRIM_PAD_X * 2)
      return clamp(((px - TRIM_PAD_X) / pw) * totalDuration, 0, totalDuration)
    },
    [size.width, totalDuration],
  )

  useEffect(() => {
    const ctx = prepareCanvas2d(baseCanvasRef.current, size.width, size.height)
    if (!ctx) return

    drawTrimWaveBase(ctx, {
      width: size.width,
      height: size.height,
      peaks: pending.peaks,
      totalDuration,
      trimStart,
      trimEnd,
      timeToX,
    })
  }, [pending, size, timeToX, totalDuration, trimEnd, trimStart])

  const drawOverlay = useCallback(() => {
    const ctx = prepareCanvas2d(overlayCanvasRef.current, size.width, size.height)
    if (!ctx) return

    drawTrimWaveOverlay(ctx, {
      width: size.width,
      height: size.height,
      totalDuration,
      playheadSec: playheadStore.get().positionSec,
      timeToX,
    })
  }, [playheadStore, size.height, size.width, timeToX, totalDuration])

  usePlayheadSubscription(playheadStore, drawOverlay)

  const updateTrimStart = (rawStart: number) => {
    if (isPlaying) onPausePreview()
    const nextStart = clamp(rawStart, 0, Math.max(0, trimEnd - minGap))
    setTrimStart(nextStart)
    // Route through onSeekPreview so seekSeq invalidates the in-flight pause response
    // and the playhead never snaps back to the pre-pause position.
    onSeekPreview(nextStart)
  }

  const updateTrimEnd = (rawEnd: number) => {
    if (isPlaying) onPausePreview()
    const nextEnd = clamp(rawEnd, trimStart + minGap, pending.duration)
    setTrimEnd(nextEnd)
    if (playheadStore.get().positionSec > nextEnd) {
      onSeekPreview(trimStart)
    }
  }

  const hitTestHandle = (x: number, width: number): TrimDragMode => {
    const distStart = Math.abs(x - timeToX(trimStart, width))
    const distEnd = Math.abs(x - timeToX(trimEnd, width))

    if (distStart <= HANDLE_HIT_PX && distEnd <= HANDLE_HIT_PX) {
      return distStart <= distEnd ? 'start' : 'end'
    }
    if (distStart <= HANDLE_HIT_PX) return 'start'
    if (distEnd <= HANDLE_HIT_PX) return 'end'
    return 'seek'
  }

  const handlePointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    const rect = event.currentTarget.getBoundingClientRect()
    const width = rect.width > 0 ? rect.width : size.width
    if (width <= 0) return
    const x = event.clientX - rect.left
    const mode = hitTestHandle(x, width)

    event.currentTarget.setPointerCapture(event.pointerId)
    dragRef.current = { mode, pointerId: event.pointerId }

    if (mode === 'start' || mode === 'end') {
      setCursor('ew-resize')
    } else if (mode === 'seek') {
      const target = clamp(xToTime(x, width), trimStart, trimEnd)
      onSeekPreview(target)
    }
  }

  const handlePointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const rect = event.currentTarget.getBoundingClientRect()
    const width = rect.width > 0 ? rect.width : size.width
    if (width <= 0) return
    const x = event.clientX - rect.left
    const drag = dragRef.current

    if (!drag) {
      const hover = hitTestHandle(x, width)
      setCursor(hover === 'start' || hover === 'end' ? 'ew-resize' : 'crosshair')
      return
    }

    if (drag.mode === 'start') {
      updateTrimStart(xToTime(x, width))
    } else if (drag.mode === 'end') {
      updateTrimEnd(xToTime(x, width))
    } else if (drag.mode === 'seek') {
      const target = clamp(xToTime(x, width), trimStart, trimEnd)
      onSeekPreview(target)
    }
  }

  const endDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    const rect = event.currentTarget.getBoundingClientRect()
    const width = rect.width > 0 ? rect.width : size.width
    if (drag.mode === 'seek' && width > 0) {
      const target = clamp(xToTime(event.clientX - rect.left, width), trimStart, trimEnd)
      onSeekPreview(target)
    }
    dragRef.current = null
    setCursor('crosshair')
  }

  const cancelDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    dragRef.current = null
    setCursor('crosshair')
  }

  const selectionDuration = Math.max(0, trimEnd - trimStart)
  const channelLabel = formatChannelLabel(pending.channels, locale)
  const startSliderMax = Math.max(0.001, pending.duration - minGap)
  const startSliderPct = clamp((trimStart / startSliderMax) * 100, 0, 100)
  const endSliderSpan = Math.max(0.001, pending.duration - minGap)
  const endSliderPct = clamp(((trimEnd - minGap) / endSliderSpan) * 100, 0, 100)

  // No backdrop-click cancel: an accidental click outside the dialog would silently discard
  // trim edits. Cancel is explicit via the close button or Escape.
  return (
    <div className="modal-backdrop">
      <div
        ref={modalRef}
        className="trim-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="trim-modal-title"
        tabIndex={-1}
      >
        <header className="trim-header">
          <div className="trim-header-info">
            <span className="trim-header-icon" aria-hidden="true">
              <Scissors size={16} strokeWidth={1.85} />
            </span>
            <div className="trim-header-text">
              <h2 id="trim-modal-title">{t.trimTitle}</h2>
              <p title={pending.fileName}>
                {pending.fileName} · {formatSampleRateLocalized(pending.sampleRate, locale)} · {channelLabel} ·{' '}
                {formatTime(pending.duration)}
              </p>
            </div>
          </div>

          <button
            type="button"
            className="btn btn--ghost btn--icon"
            onClick={onCancel}
            aria-label={t.trimCloseAria}
            title={t.trimCloseTitle}
          >
            <X size={15} strokeWidth={1.85} aria-hidden="true" />
          </button>
        </header>

        <div className="trim-body">
          <div
            ref={wrapRef}
            className="trim-canvas-wrap"
            style={{ cursor }}
            onPointerDown={handlePointerDown}
            onPointerMove={handlePointerMove}
            onPointerUp={endDrag}
            onPointerCancel={cancelDrag}
          >
            <canvas ref={baseCanvasRef} className="trim-canvas" />
            <canvas ref={overlayCanvasRef} className="trim-overlay" aria-hidden="true" />
          </div>

          <div className="trim-sliders">
            <label className="trim-slider-field">
              <span className="trim-slider-head">
                <span>{t.trimStartLabel}</span>
                <output>{formatTimeDetailed(trimStart)}</output>
              </span>
              <input
                className="studio-range"
                type="range"
                min={0}
                max={Math.max(0, pending.duration - minGap)}
                step={0.01}
                value={trimStart}
                style={{ '--range-progress': `${startSliderPct.toFixed(1)}%` } as React.CSSProperties}
                onChange={(event) => updateTrimStart(Number(event.target.value))}
              />
            </label>

            <label className="trim-slider-field">
              <span className="trim-slider-head">
                <span>{t.trimEndLabel}</span>
                <output>{formatTimeDetailed(trimEnd)}</output>
              </span>
              <input
                className="studio-range"
                type="range"
                min={minGap}
                max={pending.duration}
                step={0.01}
                value={trimEnd}
                style={{ '--range-progress': `${endSliderPct.toFixed(1)}%` } as React.CSSProperties}
                onChange={(event) => updateTrimEnd(Number(event.target.value))}
              />
            </label>
          </div>
        </div>

        <footer className="trim-footer">
          <div className="trim-duration">
            <span className="trim-duration-label">{t.trimDurationLabel}</span>
            <strong className="trim-duration-value">
              {formatTime(selectionDuration)}{' '}
              <span className="trim-duration-total">/ {formatTime(pending.duration)}</span>
            </strong>
          </div>

          <div className="trim-footer-actions">
            <VolumeControl
              className="trim-volume"
              sliderClassName="trim-volume-slider"
              regionAriaLabel={t.trimVolumeAria}
              sliderAriaLabel={t.trimVolumeAria}
              volume={volume}
              muted={muted}
              onChangeVolume={onChangeVolume}
              onToggleMute={onToggleMute}
            />

            <button
              type="button"
              className={`btn ${isPlaying ? 'is-playing' : ''}`}
              onClick={togglePreviewPlayback}
            >
              {isPlaying ? (
                <Pause size={14} strokeWidth={2} aria-hidden="true" />
              ) : (
                <Play size={14} strokeWidth={2} aria-hidden="true" />
              )}
              <span>{isPlaying ? t.trimStop : t.trimPlay}</span>
              <kbd className="kbd">Space</kbd>
            </button>

            <button
              type="button"
              className="btn btn--ghost"
              onClick={() => onConfirm(0, pending.duration)}
            >
              {t.trimUseFull}
            </button>

            <button
              ref={applyButtonRef}
              type="button"
              className="btn btn--primary"
              onClick={() => onConfirm(trimStart, trimEnd)}
            >
              {t.trimApply}
            </button>
          </div>
        </footer>
      </div>
    </div>
  )
}
