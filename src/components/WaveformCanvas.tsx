import type React from 'react'
import { useCallback, useEffect, useRef, useState } from 'react'
import { Crosshair, Grid3x3, Maximize2, ZoomIn, ZoomOut } from 'lucide-react'
import type { AnalysisRegime } from '../api/types'
import { isBarlineBeat, MIN_LOOP_GAP_SEC, shouldRenderBeatGrid } from '../lib/analysis'
import {
  drawPeakBars,
  drawRoundedRect,
  drawTimecodeBadges,
  prepareCanvas2d,
} from '../lib/canvas'
import { useElementSize, usePlayheadSync } from '../lib/dom'
import { clamp, formatTime } from '../lib/format'
import { useI18n } from '../lib/i18n'
import { CANVAS_THEME } from '../lib/theme'

export interface WaveformCanvasProps {
  peaks: [number, number][]
  duration: number
  start: number
  end: number
  crossfadeMs: number
  playheadRef: React.MutableRefObject<number>
  isPlaying: boolean
  beatTimes: number[]
  beatsPerBar?: number | null
  downbeatOffset?: number
  regime?: AnalysisRegime | null
  showBeats: boolean
  disabled?: boolean
  onChangeBounds: (nextStart: number, nextEnd: number) => void
  /** Fired once when a bounds drag or region selection ends, with the final committed bounds. */
  onCommitBounds?: (nextStart: number, nextEnd: number) => void
  onSeek: (timeSec: number) => void
  onToggleBeats: () => void
}

const TOP_BAR_H = 22
const RULER_H = 20
const PAD_X = 12
const MIN_ZOOM = 1
const MAX_ZOOM = 64
const HANDLE_HIT_PX = 10
// Movement beyond this pixel threshold turns a plain seek click into a region selection drag.
const SELECT_THRESHOLD_PX = 4
const RULER_STEPS = [0.25, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300]

type DragMode = 'start' | 'end' | 'move' | 'seek' | 'select' | null

interface DragState {
  mode: DragMode
  pointerId: number
  originX: number
  originStart: number
  originEnd: number
  originTime: number
  lastBounds: [number, number] | null
}

export function WaveformCanvas({
  peaks,
  duration,
  start,
  end,
  crossfadeMs,
  playheadRef,
  isPlaying,
  beatTimes,
  beatsPerBar = 4,
  downbeatOffset = 0,
  regime = null,
  showBeats,
  disabled = false,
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

  const size = useElementSize(stageRef)
  const [zoom, setZoom] = useState(1)
  const [viewStart, setViewStart] = useState(0)
  const [cursor, setCursor] = useState<string>('crosshair')

  const dragRef = useRef<DragState | null>(null)
  const selectBandRef = useRef<{ from: number; to: number } | null>(null)
  const panDragRef = useRef<{ pointerId: number; originX: number; originViewStart: number } | null>(
    null,
  )

  const safeDuration = Math.max(0.001, duration)
  const viewDuration = safeDuration / zoom
  const maxViewStart = Math.max(0, safeDuration - viewDuration)
  const clampedViewStart = clamp(viewStart, 0, maxViewStart)
  const plotWidth = Math.max(1, size.width - PAD_X * 2)

  useEffect(() => {
    setZoom(1)
    setViewStart(0)
  }, [peaks, duration])

  const timeToX = useCallback(
    (timeSec: number) => {
      if (size.width <= 0) return PAD_X
      return PAD_X + ((timeSec - clampedViewStart) / viewDuration) * plotWidth
    },
    [clampedViewStart, plotWidth, size.width, viewDuration],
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

  useEffect(() => {
    const stage = stageRef.current
    if (!stage) return

    const onWheel = (event: WheelEvent) => {
      if (size.width <= 0 || duration <= 0) return
      event.preventDefault()

      const horizontalPan = event.shiftKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)
      if (horizontalPan) {
        if (zoom <= 1) return
        const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY
        const panSec = (delta / size.width) * viewDuration * 0.85
        setViewStart((prev) => clamp(prev + panSec, 0, maxViewStart))
        return
      }

      const rect = stage.getBoundingClientRect()
      const cursorRatio = clamp((event.clientX - rect.left) / Math.max(1, rect.width), 0, 1)
      const factor = event.deltaY < 0 ? 1.28 : 1 / 1.28
      applyZoom(zoom * factor, cursorRatio)
    }

    // Non-passive listener lets wheel zoom call preventDefault without console warnings.
    stage.addEventListener('wheel', onWheel, { passive: false })
    return () => stage.removeEventListener('wheel', onWheel)
  }, [applyZoom, duration, maxViewStart, size.width, viewDuration, zoom])

  useEffect(() => {
    const ctx = prepareCanvas2d(baseCanvasRef.current, size.width, size.height)
    if (!ctx) return

    const { width, height } = size
    const plotLeft = PAD_X
    const plotRight = Math.max(plotLeft + 1, width - PAD_X)
    const waveTop = TOP_BAR_H
    const waveBottom = Math.max(waveTop + 24, height - RULER_H)
    const waveMidY = (waveTop + waveBottom) / 2
    const waveHalfH = Math.max(8, (waveBottom - waveTop) * 0.39)

    const wellGrad = ctx.createLinearGradient(0, waveTop, 0, waveBottom)
    wellGrad.addColorStop(0, CANVAS_THEME.bgInset)
    wellGrad.addColorStop(0.5, CANVAS_THEME.bgWellMid)
    wellGrad.addColorStop(1, CANVAS_THEME.bgInset)
    ctx.fillStyle = wellGrad
    ctx.fillRect(0, 0, width, height)

    ctx.fillStyle = CANVAS_THEME.bgTopBar
    ctx.fillRect(0, 0, width, TOP_BAR_H)
    ctx.strokeStyle = CANVAS_THEME.chromeBorder
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(0, TOP_BAR_H - 0.5)
    ctx.lineTo(width, TOP_BAR_H - 0.5)
    ctx.stroke()

    ctx.fillStyle = CANVAS_THEME.bgRuler
    ctx.fillRect(0, waveBottom, width, height - waveBottom)
    ctx.strokeStyle = CANVAS_THEME.chromeBorder
    ctx.beginPath()
    ctx.moveTo(0, waveBottom + 0.5)
    ctx.lineTo(width, waveBottom + 0.5)
    ctx.stroke()

    ctx.strokeStyle = CANVAS_THEME.gridSubtle
    ctx.beginPath()
    ctx.moveTo(plotLeft, waveMidY - waveHalfH * 0.5)
    ctx.lineTo(plotRight, waveMidY - waveHalfH * 0.5)
    ctx.moveTo(plotLeft, waveMidY + waveHalfH * 0.5)
    ctx.lineTo(plotRight, waveMidY + waveHalfH * 0.5)
    ctx.stroke()

    ctx.strokeStyle = CANVAS_THEME.zeroLine
    ctx.beginPath()
    ctx.moveTo(plotLeft, waveMidY)
    ctx.lineTo(plotRight, waveMidY)
    ctx.stroke()

    const viewEnd = clampedViewStart + viewDuration
    const startX = timeToX(start)
    const endX = timeToX(end)
    const barStride = Math.max(1, beatsPerBar ?? 4)

    if (showBeats && hasBeatGrid) {
      for (let i = 0; i < beatTimes.length; i += 1) {
        const bt = beatTimes[i]
        if (bt < clampedViewStart || bt > viewEnd) continue
        const x = Math.round(timeToX(bt)) + 0.5
        if (x < plotLeft || x > plotRight) continue
        ctx.strokeStyle = isBarlineBeat(i, barStride, downbeatOffset)
          ? CANVAS_THEME.barline
          : CANVAS_THEME.beatLine
        ctx.lineWidth = 1
        ctx.beginPath()
        ctx.moveTo(x, waveTop)
        ctx.lineTo(x, waveBottom)
        ctx.stroke()
      }
    }

    ctx.fillStyle = CANVAS_THEME.dimShade
    if (startX > plotLeft) {
      ctx.fillRect(plotLeft, waveTop, Math.min(plotRight, startX) - plotLeft, waveBottom - waveTop)
    }
    if (endX < plotRight) {
      const left = Math.max(plotLeft, endX)
      ctx.fillRect(left, waveTop, plotRight - left, waveBottom - waveTop)
    }

    const fadeSec = crossfadeMs / 1000
    if (fadeSec > 0 && end > start) {
      const drawFadeZone = (t0: number, t1: number, color0: string, color1: string) => {
        const x0 = clamp(timeToX(t0), plotLeft, plotRight)
        const x1 = clamp(timeToX(t1), plotLeft, plotRight)
        if (x1 <= x0) return
        const zoneW = Math.max(1.5, x1 - x0)
        const grad = ctx.createLinearGradient(x0, 0, x0 + zoneW, 0)
        grad.addColorStop(0, color0)
        grad.addColorStop(1, color1)
        ctx.fillStyle = grad
        ctx.fillRect(x0, waveTop, zoneW, waveBottom - waveTop)
      }

      drawFadeZone(
        start,
        Math.min(end, start + fadeSec),
        CANVAS_THEME.headFadeStrong,
        CANVAS_THEME.headFadeSoft,
      )
      drawFadeZone(
        Math.max(start, end - fadeSec),
        end,
        CANVAS_THEME.tailFadeSoft,
        CANVAS_THEME.tailFadeStrong,
      )
    }

    const activeWaveGrad = ctx.createLinearGradient(0, waveTop, 0, waveBottom)
    activeWaveGrad.addColorStop(0, CANVAS_THEME.waveActiveEdge)
    activeWaveGrad.addColorStop(0.5, CANVAS_THEME.waveActiveMid)
    activeWaveGrad.addColorStop(1, CANVAS_THEME.waveActiveEdge)

    if (duration > 0) {
      drawPeakBars(ctx, {
        peaks,
        plotLeft,
        plotWidth: Math.max(1, plotRight - plotLeft),
        midY: waveMidY,
        halfH: waveHalfH,
        totalDuration: safeDuration,
        viewStart: clampedViewStart,
        viewDuration,
        activeStart: start,
        activeEnd: end,
        activeFill: activeWaveGrad,
        inactiveFill: CANVAS_THEME.waveInactive,
      })
    }

    if (duration > 0 && plotRight - plotLeft > 60) {
      const targetTickCount = Math.max(3, Math.floor((plotRight - plotLeft) / 104))
      const rawStep = viewDuration / targetTickCount
      const stepSec = RULER_STEPS.find((s) => s >= rawStep) ?? 300
      const firstTick = Math.ceil(clampedViewStart / stepSec) * stepSec

      ctx.font = `400 10px ${CANVAS_THEME.fontMono}`
      ctx.textBaseline = 'middle'
      ctx.fillStyle = CANVAS_THEME.textMuted
      ctx.strokeStyle = CANVAS_THEME.rulerTick
      ctx.lineWidth = 1

      for (let tickSec = firstTick; tickSec <= viewEnd + 1e-6; tickSec += stepSec) {
        const x = Math.round(timeToX(tickSec)) + 0.5
        if (x < plotLeft || x > plotRight) continue
        ctx.beginPath()
        ctx.moveTo(x, waveBottom)
        ctx.lineTo(x, waveBottom + 4)
        ctx.stroke()

        const mins = Math.floor(tickSec / 60)
        const secs = tickSec - mins * 60
        const label =
          stepSec < 1
            ? `${mins}:${secs.toFixed(1).padStart(4, '0')}`
            : `${mins}:${Math.round(secs).toString().padStart(2, '0')}`
        ctx.textAlign = x > plotRight - 28 ? 'right' : x < plotLeft + 24 ? 'left' : 'center'
        ctx.fillText(label, x, waveBottom + RULER_H / 2 + 1)
      }
    }

    const barLeft = clamp(startX, plotLeft, plotRight)
    const barRight = clamp(endX, plotLeft, plotRight)
    if (barRight > barLeft) {
      ctx.fillStyle = CANVAS_THEME.accentTopBarFill
      ctx.fillRect(barLeft, 1, barRight - barLeft, TOP_BAR_H - 2)
      ctx.fillStyle = CANVAS_THEME.accentTopBarLine
      ctx.fillRect(barLeft, TOP_BAR_H - 2, barRight - barLeft, 1.5)

      if (barRight - barLeft >= 74) {
        ctx.font = `600 10px ${CANVAS_THEME.fontMono}`
        ctx.fillStyle = CANVAS_THEME.accentLabel
        ctx.textAlign = 'center'
        ctx.textBaseline = 'middle'
        ctx.fillText(formatTime(Math.max(0, end - start)), (barLeft + barRight) / 2, TOP_BAR_H / 2)
      }
    }

    const drawBoundaryLine = (x: number) => {
      if (x < -12 || x > width + 12) return
      const crispX = Math.round(x) + 0.5
      ctx.strokeStyle = CANVAS_THEME.accent
      ctx.lineWidth = 1.5
      ctx.beginPath()
      ctx.moveTo(crispX, 0)
      ctx.lineTo(crispX, waveBottom)
      ctx.stroke()

      const pillW = 9
      const pillH = 16
      const pillX = clamp(x - pillW / 2, 0.5, width - pillW - 0.5)
      drawRoundedRect(ctx, pillX, 3, pillW, pillH, 3)
      ctx.fillStyle = CANVAS_THEME.accent
      ctx.fill()

      ctx.strokeStyle = CANVAS_THEME.accentInk
      ctx.lineWidth = 1.2
      ctx.beginPath()
      ctx.moveTo(pillX + pillW / 2, 6.5)
      ctx.lineTo(pillX + pillW / 2, 15.5)
      ctx.stroke()
    }

    drawBoundaryLine(startX)
    drawBoundaryLine(endX)

    drawTimecodeBadges(ctx, {
      width,
      badgeY: TOP_BAR_H + 6,
      offsetX: 7,
      startSec: start,
      endSec: end,
      startX,
      endX,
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

    ctx.clearRect(0, 0, size.width, size.height)

    const band = selectBandRef.current
    if (band) {
      const bandLeft = timeToX(Math.min(band.from, band.to))
      const bandRight = timeToX(Math.max(band.from, band.to))
      const bandBottom = Math.max(TOP_BAR_H, size.height - RULER_H)
      ctx.fillStyle = CANVAS_THEME.accentTopBarFill
      ctx.fillRect(bandLeft, TOP_BAR_H, Math.max(1, bandRight - bandLeft), bandBottom - TOP_BAR_H)
      ctx.strokeStyle = CANVAS_THEME.accent
      ctx.lineWidth = 1
      ctx.beginPath()
      ctx.moveTo(Math.round(bandLeft) + 0.5, TOP_BAR_H)
      ctx.lineTo(Math.round(bandLeft) + 0.5, bandBottom)
      ctx.moveTo(Math.round(bandRight) + 0.5, TOP_BAR_H)
      ctx.lineTo(Math.round(bandRight) + 0.5, bandBottom)
      ctx.stroke()
    }

    const current = playheadRef.current
    const viewEnd = clampedViewStart + viewDuration
    if (!Number.isFinite(current) || current < clampedViewStart || current > viewEnd) return

    const x = timeToX(current)
    const crispX = Math.round(x) + 0.5

    ctx.save()
    ctx.shadowColor = CANVAS_THEME.playheadShadow
    ctx.shadowBlur = 4
    ctx.strokeStyle = CANVAS_THEME.playhead
    ctx.lineWidth = 1.5
    ctx.beginPath()
    ctx.moveTo(crispX, 0)
    ctx.lineTo(crispX, Math.max(TOP_BAR_H, size.height - RULER_H))
    ctx.stroke()

    ctx.fillStyle = CANVAS_THEME.playhead
    ctx.beginPath()
    ctx.moveTo(x - 5, 0)
    ctx.lineTo(x + 5, 0)
    ctx.lineTo(x, 6)
    ctx.closePath()
    ctx.fill()
    ctx.restore()
  }, [clampedViewStart, playheadRef, size.height, size.width, timeToX, viewDuration])

  usePlayheadSync(isPlaying, drawOverlay, playheadRef)

  const hitTestMode = (x: number, y: number): DragMode => {
    const startX = timeToX(start)
    const endX = timeToX(end)

    if (!disabled) {
      const distStart = Math.abs(x - startX)
      const distEnd = Math.abs(x - endX)
      const hitsStart = distStart <= HANDLE_HIT_PX
      const hitsEnd = distEnd <= HANDLE_HIT_PX

      if (hitsStart && hitsEnd) return distStart <= distEnd ? 'start' : 'end'
      if (hitsStart) return 'start'
      if (hitsEnd) return 'end'
      if (y <= TOP_BAR_H && x >= startX && x <= endX) return 'move'
    }

    return 'seek'
  }

  const handlePointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || duration <= 0) return
    const rect = event.currentTarget.getBoundingClientRect()
    const width = rect.width > 0 ? rect.width : size.width
    const x = event.clientX - rect.left
    const y = event.clientY - rect.top
    const mode = hitTestMode(x, y)
    if (!mode) return

    const originTime = clamp(xToTimeAt(x, width), 0, duration)
    event.currentTarget.setPointerCapture(event.pointerId)
    dragRef.current = {
      mode,
      pointerId: event.pointerId,
      originX: x,
      originStart: start,
      originEnd: end,
      originTime,
      lastBounds: null,
    }

    if (mode === 'move') {
      setCursor('grabbing')
    } else if (mode === 'start' || mode === 'end') {
      setCursor('ew-resize')
    } else if (mode === 'seek' && disabled) {
      // While region selection is disabled (during analysis), seek immediately on press.
      onSeek(originTime)
      drawOverlay()
    }
  }

  const handlePointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (duration <= 0) return
    const rect = event.currentTarget.getBoundingClientRect()
    const width = rect.width > 0 ? rect.width : size.width
    const x = event.clientX - rect.left
    const y = event.clientY - rect.top

    const drag = dragRef.current
    if (!drag) {
      const hoverMode = hitTestMode(x, y)
      setCursor(
        hoverMode === 'start' || hoverMode === 'end'
          ? 'ew-resize'
          : hoverMode === 'move'
            ? 'grab'
            : 'crosshair',
      )
      return
    }

    if (drag.mode === 'start') {
      const nextStart = clamp(xToTimeAt(x, width), 0, Math.max(0, drag.originEnd - MIN_LOOP_GAP_SEC))
      onChangeBounds(nextStart, drag.originEnd)
      drag.lastBounds = [nextStart, drag.originEnd]
    } else if (drag.mode === 'end') {
      const nextEnd = clamp(xToTimeAt(x, width), drag.originStart + MIN_LOOP_GAP_SEC, duration)
      onChangeBounds(drag.originStart, nextEnd)
      drag.lastBounds = [drag.originStart, nextEnd]
    } else if (drag.mode === 'move') {
      const movePlotWidth = Math.max(1, width - PAD_X * 2)
      const deltaSec = ((x - drag.originX) / movePlotWidth) * viewDuration
      const span = drag.originEnd - drag.originStart
      const nextStart = clamp(drag.originStart + deltaSec, 0, Math.max(0, duration - span))
      onChangeBounds(nextStart, nextStart + span)
      drag.lastBounds = [nextStart, nextStart + span]
    } else if (drag.mode === 'seek') {
      const clampedTime = clamp(xToTimeAt(x, width), 0, duration)
      // Promote the plain seek click into a region-selection drag past the threshold.
      if (!disabled && Math.abs(x - drag.originX) > SELECT_THRESHOLD_PX) {
        drag.mode = 'select'
        selectBandRef.current = { from: drag.originTime, to: clampedTime }
        drawOverlay()
      } else if (disabled) {
        onSeek(clampedTime)
        drawOverlay()
      }
    } else if (drag.mode === 'select') {
      const band = selectBandRef.current
      selectBandRef.current = {
        from: band?.from ?? drag.originTime,
        to: clamp(xToTimeAt(x, width), 0, duration),
      }
      drawOverlay()
    }
  }

  const endDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    const finalMode = drag.mode
    const lastBounds = drag.lastBounds
    const originTime = drag.originTime
    const band = selectBandRef.current
    selectBandRef.current = null
    dragRef.current = null
    setCursor('crosshair')
    drawOverlay()

    if (finalMode === 'select' && band) {
      const selStart = clamp(Math.min(band.from, band.to), 0, duration)
      const selEnd = clamp(Math.max(band.from, band.to), 0, duration)
      if (selEnd - selStart >= MIN_LOOP_GAP_SEC) {
        onChangeBounds(selStart, selEnd)
        onCommitBounds?.(selStart, selEnd)
      }
    } else if (finalMode === 'seek' && !disabled) {
      // Plain click outside handles seeks on release so starting a region drag never jumps audio.
      onSeek(originTime)
      drawOverlay()
    } else if (finalMode !== 'seek' && lastBounds) {
      onCommitBounds?.(lastBounds[0], lastBounds[1])
    }
  }

  const cancelDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    const finalMode = drag.mode
    const lastBounds = drag.lastBounds
    selectBandRef.current = null
    dragRef.current = null
    setCursor('crosshair')
    drawOverlay()

    // Aborted region selections discard the band without altering loop bounds. Handle drags
    // already updated React state during pointerMove, so commit their last bounds to stay in sync.
    if (finalMode !== 'select' && finalMode !== 'seek' && lastBounds) {
      onCommitBounds?.(lastBounds[0], lastBounds[1])
    }
  }

  const handlePanbarPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || zoom <= 1) return
    const bar = panbarRef.current
    if (!bar) return
    const rect = bar.getBoundingClientRect()
    if (rect.width <= 0) return

    event.currentTarget.setPointerCapture(event.pointerId)
    const clickRatio = clamp((event.clientX - rect.left) / rect.width, 0, 1)
    const thumbLeftRatio = clampedViewStart / safeDuration
    const thumbWidthRatio = viewDuration / safeDuration

    let startView = clampedViewStart
    if (clickRatio < thumbLeftRatio || clickRatio > thumbLeftRatio + thumbWidthRatio) {
      startView = clamp(clickRatio * safeDuration - viewDuration / 2, 0, maxViewStart)
      setViewStart(startView)
    }

    panDragRef.current = {
      pointerId: event.pointerId,
      originX: event.clientX,
      originViewStart: startView,
    }
  }

  const handlePanbarPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = panDragRef.current
    const bar = panbarRef.current
    if (!drag || !bar) return
    const rect = bar.getBoundingClientRect()
    if (rect.width <= 0) return

    const deltaRatio = (event.clientX - drag.originX) / rect.width
    setViewStart(clamp(drag.originViewStart + deltaRatio * safeDuration, 0, maxViewStart))
  }

  const endPanDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = panDragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    panDragRef.current = null
  }

  const handlePanbarKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (zoom <= 1) return
    const step = viewDuration * (event.shiftKey ? 0.5 : 0.15)
    if (event.key === 'ArrowLeft') {
      event.preventDefault()
      setViewStart((prev) => clamp(prev - step, 0, maxViewStart))
    } else if (event.key === 'ArrowRight') {
      event.preventDefault()
      setViewStart((prev) => clamp(prev + step, 0, maxViewStart))
    } else if (event.key === 'PageUp') {
      event.preventDefault()
      setViewStart((prev) => clamp(prev - viewDuration * 0.8, 0, maxViewStart))
    } else if (event.key === 'PageDown') {
      event.preventDefault()
      setViewStart((prev) => clamp(prev + viewDuration * 0.8, 0, maxViewStart))
    } else if (event.key === 'Home') {
      event.preventDefault()
      setViewStart(0)
    } else if (event.key === 'End') {
      event.preventDefault()
      setViewStart(maxViewStart)
    }
  }

  const thumbLeftPct = (clampedViewStart / safeDuration) * 100
  const thumbWidthPct = clamp((viewDuration / safeDuration) * 100, 4, 100)
  const loopLeftPct = (start / safeDuration) * 100
  const loopWidthPct = clamp(((end - start) / safeDuration) * 100, 0.5, 100)

  return (
    <section className="panel waveform-panel" aria-label={t.waveformRegionAria}>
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
          style={{ cursor }}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={endDrag}
          onPointerCancel={cancelDrag}
        >
          <canvas ref={baseCanvasRef} className="waveform-canvas" />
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
            aria-valuenow={Math.round(thumbLeftPct)}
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
}
