import { isBarlineBeat } from './analysis'
import {
  type Canvas2dContext,
  drawBoundaryHandle,
  drawPeakBars,
  drawTimecodeBadges,
} from './canvas'
import { clamp, formatTime } from './format'
import { CANVAS_THEME } from './theme'

export const TOP_BAR_H = 22
const RULER_H = 20
export const PAD_X = 12

const RULER_STEPS = [0.25, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300]

export interface WaveformBaseDrawParams {
  width: number
  height: number
  peaks: [number, number][]
  duration: number
  safeDuration: number
  start: number
  end: number
  crossfadeMs: number
  beatTimes: number[]
  beatsPerBar: number | null
  downbeatOffset: number
  showBeats: boolean
  hasBeatGrid: boolean
  viewStart: number
  viewDuration: number
  timeToX: (timeSec: number) => number
}

export interface WaveformOverlayDrawParams {
  width: number
  height: number
  viewStart: number
  viewDuration: number
  selectBand: { from: number; to: number } | null
  playheadSec: number
  timeToX: (timeSec: number) => number
}

export function drawWaveformBase(
  ctx: CanvasRenderingContext2D,
  {
    width,
    height,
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
    viewStart,
    viewDuration,
    timeToX,
  }: WaveformBaseDrawParams,
): void {
  const plotLeft = PAD_X
  const plotRight = Math.max(plotLeft + 1, width - PAD_X)
  const waveTop = TOP_BAR_H
  const waveBottom = Math.max(waveTop + 24, height - RULER_H)
  const waveMidY = (waveTop + waveBottom) / 2
  const waveHalfH = Math.max(8, (waveBottom - waveTop) * 0.39)

  ctx.fillStyle = CANVAS_THEME.bgInset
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

  const viewEnd = viewStart + viewDuration
  const startX = timeToX(start)
  const endX = timeToX(end)
  const barStride = Math.max(1, beatsPerBar ?? 4)

  if (showBeats && hasBeatGrid) {
    for (let i = 0; i < beatTimes.length; i += 1) {
      const bt = beatTimes[i]
      if (bt < viewStart || bt > viewEnd) continue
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
      viewStart,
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
    const firstTick = Math.ceil(viewStart / stepSec) * stepSec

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

      let label: string
      if (stepSec < 1) {
        const totalTenths = Math.round(tickSec * 10)
        const mins = Math.floor(totalTenths / 600)
        const secs = (totalTenths - mins * 600) / 10
        label = `${mins}:${secs.toFixed(1).padStart(4, '0')}`
      } else {
        const totalSecs = Math.round(tickSec)
        const mins = Math.floor(totalSecs / 60)
        const secs = totalSecs - mins * 60
        label = `${mins}:${secs.toString().padStart(2, '0')}`
      }
      ctx.textAlign = x > plotRight - 28 ? 'right' : x < plotLeft + 24 ? 'left' : 'center'
      ctx.fillText(label, x, waveBottom + RULER_H / 2 + 1)
    }
  }

  const barLeft = clamp(startX, plotLeft, plotRight)
  const barRight = clamp(endX, plotLeft, plotRight)
  if (barRight > barLeft) {
    const barFillGrad = ctx.createLinearGradient(barLeft, 0, barRight, 0)
    barFillGrad.addColorStop(0, 'rgba(91, 164, 229, 0.16)')
    barFillGrad.addColorStop(0.5, 'rgba(232, 157, 62, 0.12)')
    barFillGrad.addColorStop(1, 'rgba(232, 157, 62, 0.18)')
    ctx.fillStyle = barFillGrad
    ctx.fillRect(barLeft, 1, barRight - barLeft, TOP_BAR_H - 2)

    const barLineGrad = ctx.createLinearGradient(barLeft, 0, barRight, 0)
    barLineGrad.addColorStop(0, CANVAS_THEME.seamHead)
    barLineGrad.addColorStop(1, CANVAS_THEME.seamTail)
    ctx.fillStyle = barLineGrad
    ctx.fillRect(barLeft, TOP_BAR_H - 2, barRight - barLeft, 1.5)

    if (barRight - barLeft >= 74) {
      ctx.font = `600 10px ${CANVAS_THEME.fontMono}`
      ctx.fillStyle = CANVAS_THEME.textPrimary
      ctx.textAlign = 'center'
      ctx.textBaseline = 'middle'
      ctx.fillText(formatTime(Math.max(0, end - start)), (barLeft + barRight) / 2, TOP_BAR_H / 2)
    }
  }

  const drawBoundaryLine = (x: number, color: string) =>
    drawBoundaryHandle(ctx, {
      x,
      width,
      lineBottom: waveBottom,
      lineWidth: 1.5,
      pillY: 3,
      pillHeight: 16,
      pillRadius: 2.5,
      gripInsetY: 3.5,
      color,
    })

  // Color-match waveform boundaries 1:1 with the Seam Scope: blue = loop start, amber = loop end.
  drawBoundaryLine(startX, CANVAS_THEME.seamHead)
  drawBoundaryLine(endX, CANVAS_THEME.seamTail)

  drawTimecodeBadges(ctx, {
    width,
    badgeY: TOP_BAR_H + 6,
    offsetX: 7,
    startSec: start,
    endSec: end,
    startX,
    endX,
    startBorderColor: CANVAS_THEME.headBadgeBorder,
    endBorderColor: CANVAS_THEME.tailBadgeBorder,
  })
}

export function drawWaveformOverlay(
  ctx: Canvas2dContext,
  {
    width,
    height,
    viewStart,
    viewDuration,
    selectBand,
    playheadSec,
    timeToX,
  }: WaveformOverlayDrawParams,
): void {
  ctx.clearRect(0, 0, width, height)

  if (selectBand) {
    const bandLeft = timeToX(Math.min(selectBand.from, selectBand.to))
    const bandRight = timeToX(Math.max(selectBand.from, selectBand.to))
    const bandBottom = Math.max(TOP_BAR_H, height - RULER_H)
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

  const viewEnd = viewStart + viewDuration
  if (!Number.isFinite(playheadSec) || playheadSec < viewStart || playheadSec > viewEnd) return

  const x = timeToX(playheadSec)
  const crispX = Math.round(x) + 0.5
  const playheadBottom = Math.max(TOP_BAR_H, height - RULER_H)

  ctx.save()
  ctx.strokeStyle = CANVAS_THEME.playheadShadow
  ctx.lineWidth = 4
  ctx.beginPath()
  ctx.moveTo(crispX, 0)
  ctx.lineTo(crispX, playheadBottom)
  ctx.stroke()

  ctx.strokeStyle = CANVAS_THEME.playhead
  ctx.lineWidth = 1.5
  ctx.beginPath()
  ctx.moveTo(crispX, 0)
  ctx.lineTo(crispX, playheadBottom)
  ctx.stroke()

  ctx.fillStyle = CANVAS_THEME.playheadShadow
  ctx.beginPath()
  ctx.moveTo(x - 6.5, 0)
  ctx.lineTo(x + 6.5, 0)
  ctx.lineTo(x, 7.5)
  ctx.closePath()
  ctx.fill()

  ctx.fillStyle = CANVAS_THEME.playhead
  ctx.beginPath()
  ctx.moveTo(x - 5, 0)
  ctx.lineTo(x + 5, 0)
  ctx.lineTo(x, 6)
  ctx.closePath()
  ctx.fill()
  ctx.restore()
}
