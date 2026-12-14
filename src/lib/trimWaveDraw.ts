import { drawBoundaryHandle, drawPeakBars, drawTimecodeBadges } from './canvas'
import { CANVAS_THEME } from './theme'

export const TRIM_PAD_X = 12

export interface TrimWaveBaseDrawParams {
  width: number
  height: number
  peaks: readonly [number, number][]
  totalDuration: number
  trimStart: number
  trimEnd: number
  timeToX: (timeSec: number) => number
}

export interface TrimWaveOverlayDrawParams {
  width: number
  height: number
  totalDuration: number
  playheadSec: number
  timeToX: (timeSec: number) => number
}

export function drawTrimWaveBase(
  ctx: CanvasRenderingContext2D,
  { width, height, peaks, totalDuration, trimStart, trimEnd, timeToX }: TrimWaveBaseDrawParams,
): void {
  const plotLeft = TRIM_PAD_X
  const plotRight = Math.max(plotLeft + 1, width - TRIM_PAD_X)
  const midY = height / 2
  const halfH = Math.max(10, height * 0.4)

  ctx.fillStyle = CANVAS_THEME.bgInset
  ctx.fillRect(0, 0, width, height)

  ctx.strokeStyle = CANVAS_THEME.zeroLine
  ctx.lineWidth = 1
  ctx.beginPath()
  ctx.moveTo(plotLeft, midY)
  ctx.lineTo(plotRight, midY)
  ctx.stroke()

  const startX = timeToX(trimStart)
  const endX = timeToX(trimEnd)

  ctx.fillStyle = CANVAS_THEME.dimShade
  if (startX > plotLeft) {
    ctx.fillRect(plotLeft, 0, Math.min(plotRight, startX) - plotLeft, height)
  }
  if (endX < plotRight) {
    const left = Math.max(plotLeft, endX)
    ctx.fillRect(left, 0, plotRight - left, height)
  }

  if (endX > startX) {
    ctx.fillStyle = CANVAS_THEME.accentFillSoft
    ctx.fillRect(startX, 0, endX - startX, height)
  }

  drawPeakBars(ctx, {
    peaks,
    plotLeft,
    plotWidth: Math.max(1, plotRight - plotLeft),
    midY,
    halfH,
    totalDuration,
    viewStart: 0,
    viewDuration: totalDuration,
    activeStart: trimStart,
    activeEnd: trimEnd,
    activeFill: CANVAS_THEME.waveTrimActive,
    inactiveFill: CANVAS_THEME.waveInactive,
  })

  const drawHandle = (x: number) =>
    drawBoundaryHandle(ctx, {
      x,
      width,
      lineBottom: height,
      lineWidth: 2,
      pillY: (height - 26) / 2,
      pillHeight: 26,
      pillRadius: 4,
      gripInsetY: 6,
    })

  drawHandle(startX)
  drawHandle(endX)

  drawTimecodeBadges(ctx, {
    width,
    badgeY: 6,
    offsetX: 8,
    startSec: trimStart,
    endSec: trimEnd,
    startX,
    endX,
  })
}

export function drawTrimWaveOverlay(
  ctx: CanvasRenderingContext2D,
  { width, height, totalDuration, playheadSec, timeToX }: TrimWaveOverlayDrawParams,
): void {
  ctx.clearRect(0, 0, width, height)

  if (!Number.isFinite(playheadSec) || playheadSec < 0 || playheadSec > totalDuration) return

  const crispX = Math.round(timeToX(playheadSec)) + 0.5
  ctx.strokeStyle = CANVAS_THEME.playhead
  ctx.lineWidth = 1.5
  ctx.beginPath()
  ctx.moveTo(crispX, 0)
  ctx.lineTo(crispX, height)
  ctx.stroke()
}
