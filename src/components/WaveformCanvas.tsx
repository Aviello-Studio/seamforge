import { memo, useCallback, useEffect, useEffectEvent, useRef, useState } from 'react'
import { Crosshair, Grid3x3, Maximize2, ZoomIn, ZoomOut } from 'lucide-react'
import type { AnalysisRegime } from '../api/types'
import { shouldRenderBeatGrid } from '../lib/analysis'
import { prepareCanvas2d } from '../lib/canvas'
import { isTextEditableTarget, useElementSize, useRafCoalesced } from '../lib/dom'
import { clamp } from '../lib/format'
import { useI18n } from '../lib/i18n'
import { type PlayheadStore, usePlayheadSubscription } from '../lib/playheadStore'
import { type SelectBand, useWaveformDrag } from '../lib/useWaveformDrag'
import { drawWaveformBase, drawWaveformOverlay, PAD_X } from '../lib/waveformDraw'

export interface WaveformCanvasProps {
  peaks: [number, number][]
  duration: number
  start: number
  end: number
  crossfadeMs: number
  playheadStore: PlayheadStore
  beatTimes: number[]
  beatsPerBar?: number | null
  downbeatOffset?: number
  regime?: AnalysisRegime | null
  showBeats: boolean
  disabled?: boolean
  shortcutsBlocked?: boolean
  onChangeBounds: (nextStart: number, nextEnd: number) => void
  /** Fired once when a bounds drag or region selection ends, with the final committed bounds. */
  onCommitBounds?: (nextStart: number, nextEnd: number) => void
  onSeek: (timeSec: number) => void
  onToggleBeats: () => void
}

const MIN_ZOOM = 1
const MAX_ZOOM = 64

export const WaveformCanvas = memo(function WaveformCanvas({
  peaks,
  duration,
  start,
  end,
  crossfadeMs,
  playheadStore,
  beatTimes,
  beatsPerBar = 4,
  downbeatOffset = 0,
  regime = null,
  showBeats,
  disabled = false,
  shortcutsBlocked = false,
  onChangeBounds,
  onCommitBounds,
  onSeek,
  onToggleBeats,
}: WaveformCanvasProps) {
  const { t } = useI18n()
  const hasBeatGrid = shouldRenderBeatGrid(regime, beatTimes)
  const stageRef = useRef<HTMLDivElement | null>(null)
  const baseCanvasRef = useRef<HTMLCanvasElement | null>(null)
  const overlayCanvasRef = useRef<HTMLCanvasElement | null>(null)
  const panbarRef = useRef<HTMLDivElement | null>(null)
  const selectBandRef = useRef<SelectBand | null>(null)

  const size = useElementSize(stageRef)
  const [zoom, setZoom] = useState(1)
  const [viewStart, setViewStart] = useState(0)

  const safeDuration = Math.max(0.001, duration)
  const viewDuration = safeDuration / zoom
  const maxViewStart = Math.max(0, safeDuration - viewDuration)
  const clampedViewStart = clamp(viewStart, 0, maxViewStart)

  useEffect(() => {
    setZoom(1)
    setViewStart(0)
  }, [peaks, duration])

  const timeToX = useCallback(
    (timeSec: number, widthOverride?: number) => {
      const w = widthOverride && widthOverride > 0 ? widthOverride : size.width
      if (w <= 0) return PAD_X
      const pw = Math.max(1, w - PAD_X * 2)
      return PAD_X + ((timeSec - clampedViewStart) / viewDuration) * pw
    },
    [clampedViewStart, size.width, viewDuration],
  )

  // Rect-aware pointer-to-time mapping so interaction stays correct even before the
  // ResizeObserver-driven `size` state arrives (identical math once size matches the rect).
  const xToTimeAt = useCallback(
    (px: number, width: number) => {
      const w = width > 0 ? width : size.width
      if (w <= 0) return 0
      const pw = Math.max(1, w - PAD_X * 2)
      return clampedViewStart + ((px - PAD_X) / pw) * viewDuration
    },
    [clampedViewStart, size.width, viewDuration],
  )

  const applyZoom = useCallback(
    (nextZoomRaw: number, anchorRatio = 0.5) => {
      const nextZoom = clamp(nextZoomRaw, MIN_ZOOM, MAX_ZOOM)
      const ratio = clamp(anchorRatio, 0, 1)
      const currentViewDur = safeDuration / zoom
      const currentStart = clamp(viewStart, 0, Math.max(0, safeDuration - currentViewDur))
      const anchorTime = currentStart + currentViewDur * ratio
      const nextViewDur = safeDuration / nextZoom
      const nextStart = clamp(
        anchorTime - nextViewDur * ratio,
        0,
        Math.max(0, safeDuration - nextViewDur),
      )
      setZoom(nextZoom)
      setViewStart(nextStart)
    },
    [safeDuration, viewStart, zoom],
  )

  const handleZoomToSeam = () => {
    if (duration <= 0) return
    const targetWindow = Math.min(safeDuration, Math.max(3, Math.min(8, (end - start) * 0.45)))
    const nextZoom = clamp(safeDuration / targetWindow, MIN_ZOOM, MAX_ZOOM)
    const nextViewDur = safeDuration / nextZoom
    setZoom(nextZoom)
    setViewStart(clamp(end - nextViewDur * 0.65, 0, Math.max(0, safeDuration - nextViewDur)))
  }

  const handleWheel = useEffectEvent((event: WheelEvent) => {
    const stage = stageRef.current
    if (!stage || duration <= 0) return
    const rect = stage.getBoundingClientRect()
    const stageWidth = size.width > 0 ? size.width : rect.width
    if (stageWidth <= 0) return
    event.preventDefault()

    const horizontalPan = event.shiftKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)
    if (horizontalPan) {
      if (zoom <= 1) return
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY
      if (delta === 0) return
      const panSec = (delta / stageWidth) * viewDuration * 0.85
      setViewStart((prev) => clamp(prev + panSec, 0, maxViewStart))
      return
    }

    if (event.deltaY === 0) return
    const cursorRatio = clamp((event.clientX - rect.left) / Math.max(1, rect.width), 0, 1)
    const factor = event.deltaY < 0 ? 1.28 : 1 / 1.28
    applyZoom(zoom * factor, cursorRatio)
  })

  useEffect(() => {
    const stage = stageRef.current
    if (!stage) return

    // Non-passive listener lets wheel zoom call preventDefault without console warnings.
    stage.addEventListener('wheel', handleWheel, { passive: false })
    return () => stage.removeEventListener('wheel', handleWheel)
  }, [])

  const getKeyboardZoomAnchor = (): number => {
    const playheadSec = playheadStore.get().positionSec
    if (playheadSec >= clampedViewStart && playheadSec <= clampedViewStart + viewDuration) {
      return clamp((playheadSec - clampedViewStart) / viewDuration, 0, 1)
    }
    return 0.5
  }

  const handleWaveformKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.defaultPrevented || shortcutsBlocked || duration <= 0 || event.altKey) return
    const target = event.target instanceof HTMLElement ? event.target : null
    if (isTextEditableTarget(target)) return

    const hasCtrlOrMeta = event.ctrlKey || event.metaKey
    if (
      event.code === 'Equal' ||
      event.code === 'NumpadAdd' ||
      event.key === '+' ||
      event.key === '='
    ) {
      if (!hasCtrlOrMeta && target?.tagName === 'SELECT') return
      event.preventDefault()
      applyZoom(zoom * 1.5, getKeyboardZoomAnchor())
      return
    }
    if (event.code === 'Minus' || event.code === 'NumpadSubtract' || event.key === '-') {
      if (!hasCtrlOrMeta && target?.tagName === 'SELECT') return
      event.preventDefault()
      applyZoom(zoom / 1.5, getKeyboardZoomAnchor())
      return
    }
    if ((event.code === 'Digit0' || event.code === 'Numpad0') && !event.shiftKey) {
      if (!hasCtrlOrMeta && target?.tagName === 'SELECT') return
      event.preventDefault()
      setZoom(1)
      setViewStart(0)
      return
    }
    if (hasCtrlOrMeta) return

    if (event.code === 'KeyZ' && !event.repeat && target?.tagName !== 'SELECT') {
      event.preventDefault()
      handleZoomToSeam()
      return
    }

    if ((event.code === 'ArrowLeft' || event.code === 'ArrowRight') && zoom > 1) {
      if (target && target.closest('input, select, textarea, [role="scrollbar"]')) return
      event.preventDefault()
      const step = viewDuration * (event.shiftKey ? 0.45 : 0.15)
      setViewStart((prev) =>
        clamp(event.code === 'ArrowLeft' ? prev - step : prev + step, 0, maxViewStart),
      )
    }
  })

  useEffect(() => {
    window.addEventListener('keydown', handleWaveformKeyDown, true)
    return () => window.removeEventListener('keydown', handleWaveformKeyDown, true)
  }, [])

  useEffect(() => {
    const ctx = prepareCanvas2d(baseCanvasRef.current, size.width, size.height)
    if (!ctx) return

    drawWaveformBase(ctx, {
      width: size.width,
      height: size.height,
      peaks,
      duration,
      safeDuration,
      start,
      end,
      crossfadeMs,
      beatTimes,
      beatsPerBar,
      downbeatOffset,
      showBeats,
      hasBeatGrid,
      viewStart: clampedViewStart,
      viewDuration,
      timeToX,
    })
  }, [
    beatTimes,
    beatsPerBar,
    clampedViewStart,
    crossfadeMs,
    downbeatOffset,
    duration,
    end,
    hasBeatGrid,
    peaks,
    safeDuration,
    showBeats,
    size,
    start,
    timeToX,
    viewDuration,
  ])

  const drawOverlay = useCallback(() => {
    const ctx = prepareCanvas2d(overlayCanvasRef.current, size.width, size.height)
    if (!ctx) return

    drawWaveformOverlay(ctx, {
      width: size.width,
      height: size.height,
      viewStart: clampedViewStart,
      viewDuration,
      selectBand: selectBandRef.current,
      playheadSec: playheadStore.get().positionSec,
      timeToX,
    })
  }, [clampedViewStart, playheadStore, size.dpr, size.height, size.width, timeToX, viewDuration])

  const scheduleOverlay = useRafCoalesced(drawOverlay)

  useEffect(() => {
    scheduleOverlay()
  }, [drawOverlay, scheduleOverlay])

  usePlayheadSubscription(playheadStore, scheduleOverlay)

  const {
    handlePointerDown,
    handlePointerMove,
    handlePointerLeave,
    endDrag,
    cancelDrag,
    handlePanbarPointerDown,
    handlePanbarPointerMove,
    endPanDrag,
    handlePanbarKeyDown,
  } = useWaveformDrag({
    duration,
    safeDuration,
    start,
    end,
    zoom,
    clampedViewStart,
    viewDuration,
    maxViewStart,
    stageWidth: size.width,
    disabled,
    stageRef,
    panbarRef,
    selectBandRef,
    timeToX,
    xToTimeAt,
    drawOverlay: scheduleOverlay,
    setViewStart,
    onChangeBounds,
    onCommitBounds,
    onSeek,
  })

  const thumbLeftPct = (clampedViewStart / safeDuration) * 100
  const thumbWidthPct = clamp((viewDuration / safeDuration) * 100, 4, 100)
  const panProgressPct = maxViewStart > 0 ? Math.round((clampedViewStart / maxViewStart) * 100) : 0
  const loopLeftPct = (start / safeDuration) * 100
  const loopWidthPct = clamp(((end - start) / safeDuration) * 100, 0.5, 100)

  return (
    <section className="panel" aria-label={t.waveformRegionAria}>
      <div className="panel-header waveform-toolbar">
        <div className="waveform-toolbar-group">
          <div className="waveform-zoom-group" role="group" aria-label={t.waveformZoomGroupAria}>
            <button
              type="button"
              className="btn btn--ghost btn--icon"
              onClick={() => applyZoom(zoom / 1.5)}
              disabled={zoom <= MIN_ZOOM}
              aria-label={t.waveformZoomOut}
              title={t.waveformZoomOut}
            >
              <ZoomOut size={14} strokeWidth={1.85} aria-hidden="true" />
            </button>
            <button
              type="button"
              className={`waveform-zoom-badge ${zoom > MIN_ZOOM ? 'is-resettable' : ''}`}
              onClick={() => {
                setZoom(1)
                setViewStart(0)
              }}
              disabled={zoom <= MIN_ZOOM}
              aria-label={zoom > MIN_ZOOM ? t.waveformFitTrackTitle : t.waveformZoomCurrentAria}
              title={zoom > MIN_ZOOM ? t.waveformFitTrackTitle : undefined}
            >
              {zoom.toFixed(1)}×
            </button>
            <button
              type="button"
              className="btn btn--ghost btn--icon"
              onClick={() => applyZoom(zoom * 1.5)}
              disabled={zoom >= MAX_ZOOM}
              aria-label={t.waveformZoomIn}
              title={t.waveformZoomIn}
            >
              <ZoomIn size={14} strokeWidth={1.85} aria-hidden="true" />
            </button>
          </div>

          {zoom > MIN_ZOOM && (
            <button
              type="button"
              className="btn btn--ghost"
              onClick={() => {
                setZoom(1)
                setViewStart(0)
              }}
              title={t.waveformFitTrackTitle}
            >
              <Maximize2 size={13} strokeWidth={1.85} aria-hidden="true" />
              <span>{t.waveformFitTrack}</span>
            </button>
          )}

          <button
            type="button"
            className="btn btn--ghost"
            onClick={handleZoomToSeam}
            disabled={duration <= 0}
            title={t.waveformToSeamTitle}
          >
            <Crosshair size={13} strokeWidth={1.85} aria-hidden="true" />
            <span>{t.waveformToSeam}</span>
          </button>
        </div>

        <div className="waveform-toolbar-controls">
          <button
            type="button"
            className={`btn btn--ghost waveform-beats-btn ${showBeats && hasBeatGrid ? 'is-active' : ''}`}
            onClick={onToggleBeats}
            disabled={!hasBeatGrid}
            aria-pressed={showBeats && hasBeatGrid}
            title={
              regime === 'beatlessContinuous'
                ? t.waveformBeatsBeatlessTitle
                : !hasBeatGrid
                  ? t.waveformBeatsDisabledTitle
                  : t.waveformBeatsToggleTitle
            }
          >
            <Grid3x3 size={13} strokeWidth={1.85} aria-hidden="true" />
            <span>{t.waveformBeats}</span>
          </button>
        </div>
      </div>

      <div className="waveform-well">
        <div
          id="waveform-stage"
          ref={stageRef}
          className="waveform-stage"
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerLeave={handlePointerLeave}
          onPointerUp={endDrag}
          onPointerCancel={cancelDrag}
        >
          <canvas
            ref={baseCanvasRef}
            className="waveform-canvas"
            role="img"
            aria-label={t.waveformCanvasAria}
          />
          <canvas ref={overlayCanvasRef} className="waveform-overlay" aria-hidden="true" />
        </div>

        {zoom > 1 && (
          <div
            ref={panbarRef}
            className="waveform-panbar"
            role="scrollbar"
            tabIndex={0}
            aria-controls="waveform-stage"
            aria-label={t.waveformPanbarAria}
            aria-orientation="horizontal"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={panProgressPct}
            onKeyDown={handlePanbarKeyDown}
            onPointerDown={handlePanbarPointerDown}
            onPointerMove={handlePanbarPointerMove}
            onPointerUp={endPanDrag}
            onPointerCancel={endPanDrag}
          >
            <div
              className="waveform-panbar-loop"
              style={{ left: `${loopLeftPct}%`, width: `${loopWidthPct}%` }}
            />
            <div
              className="waveform-panbar-thumb"
              style={{ left: `${thumbLeftPct}%`, width: `${thumbWidthPct}%` }}
            />
          </div>
        )}
      </div>
    </section>
  )
})
