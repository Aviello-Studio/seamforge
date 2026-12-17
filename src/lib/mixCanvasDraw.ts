import type { TransitionPreviewData } from '../api/types'
import { type Canvas2dContext, drawPeakBars, drawRoundedRect } from './canvas'
import { clamp, formatTime } from './format'
import {
  MIX_CURVE_BOTTOM_PAD,
  MIX_CURVE_PAD_X,
  MIX_CURVE_TOP_BAR_H,
  MIX_DECK_PAD_X,
} from './mixOverlayDraw'
import { CANVAS_THEME } from './theme'

export interface CompactDeckDrawParams {
  width: number
  height: number
  peaks: readonly [number, number][]
  duration: number
  activeStart: number
  activeEnd: number
  markerSec: number | null
  markerColor: string
  markerLabel?: string
  markerDraggable?: boolean
  waveColor: string
  fadeZone?: { startSec: number; endSec: number; color: string } | null
  beatTimes?: readonly number[]
  showAllBeats?: boolean
}

function drawDeckBeatMarkers(
  ctx: Canvas2dContext,
  beatTimes: readonly number[],
  duration: number,
  padX: number,
  plotW: number,
  height: number,
  fadeZone: { startSec: number; endSec: number; color: string } | null,
  showAllBeats: boolean,
): void {
  if (beatTimes.length === 0 || duration <= 0) return
  const hasZone = Boolean(fadeZone && fadeZone.endSec > fadeZone.startSec)
  if (!hasZone && !showAllBeats) return

  let firstZoneBeatIdx = -1
  if (hasZone && fadeZone) {
    for (let i = 0; i < beatTimes.length; i += 1) {
      if (beatTimes[i] >= fadeZone.startSec - 0.02) {
        firstZoneBeatIdx = i
        break
      }
    }
  }

  ctx.save()
  for (let i = 0; i < beatTimes.length; i += 1) {
    const t = beatTimes[i]
    if (t < 0 || t > duration) continue
    const inZone =
      hasZone && fadeZone !== null && t >= fadeZone.startSec - 0.02 && t <= fadeZone.endSec + 0.02
    if (!inZone && !showAllBeats) continue

    const x = Math.round(padX + (t / duration) * plotW) + 0.5
    if (inZone) {
      const rel = firstZoneBeatIdx >= 0 ? i - firstZoneBeatIdx : i
      const isBar = rel >= 0 && rel % 4 === 0
      ctx.strokeStyle = isBar ? 'rgba(247, 249, 252, 0.24)' : 'rgba(247, 249, 252, 0.11)'
      ctx.lineWidth = 1
      ctx.beginPath()
      ctx.moveTo(x, 0)
      ctx.lineTo(x, height)
      ctx.stroke()

      ctx.fillStyle = isBar ? 'rgba(247, 249, 252, 0.5)' : 'rgba(247, 249, 252, 0.24)'
      const tickH = isBar ? 4 : 2.5
      ctx.fillRect(x - 0.5, 0, 1, tickH)
      ctx.fillRect(x - 0.5, height - tickH, 1, tickH)
    } else {
      ctx.strokeStyle = 'rgba(247, 249, 252, 0.09)'
      ctx.lineWidth = 1
      ctx.beginPath()
      ctx.moveTo(x, height - 10)
      ctx.lineTo(x, height)
      ctx.stroke()
    }
  }
  ctx.restore()
}

export function drawCompactDeckWaveform(
  ctx: Canvas2dContext,
  {
    width,
    height,
    peaks,
    duration,
    activeStart,
    activeEnd,
    markerSec,
    markerColor,
    markerLabel,
    markerDraggable = false,
    waveColor,
    fadeZone = null,
    beatTimes = [],
    showAllBeats = false,
  }: CompactDeckDrawParams,
): void {
  const padX = MIX_DECK_PAD_X
  const plotW = Math.max(1, width - padX * 2)
  const midY = height / 2
  const halfH = Math.max(8, height / 2 - 8)

  ctx.fillStyle = CANVAS_THEME.bgInset
  ctx.fillRect(0, 0, width, height)

  ctx.strokeStyle = CANVAS_THEME.zeroLine
  ctx.lineWidth = 1
  ctx.beginPath()
  ctx.moveTo(padX, midY)
  ctx.lineTo(width - padX, midY)
  ctx.stroke()

  if (duration <= 0 || peaks.length === 0) return

  if (fadeZone && fadeZone.endSec > fadeZone.startSec) {
    const x0 = padX + clamp(fadeZone.startSec / duration, 0, 1) * plotW
    const x1 = padX + clamp(fadeZone.endSec / duration, 0, 1) * plotW
    ctx.fillStyle = fadeZone.color
    ctx.fillRect(x0, 0, Math.max(2, x1 - x0), height)
  }

  drawDeckBeatMarkers(ctx, beatTimes, duration, padX, plotW, height, fadeZone, showAllBeats)

  drawPeakBars(ctx, {
    peaks,
    plotLeft: padX,
    plotWidth: plotW,
    midY,
    halfH,
    totalDuration: duration,
    viewStart: 0,
    viewDuration: duration,
    activeStart,
    activeEnd,
    activeFill: waveColor,
    inactiveFill: CANVAS_THEME.waveInactive,
  })

  if (markerSec !== null && Number.isFinite(markerSec)) {
    const x = Math.round(padX + clamp(markerSec / duration, 0, 1) * plotW) + 0.5
    ctx.save()
    ctx.strokeStyle = markerColor
    ctx.lineWidth = 1.6
    ctx.beginPath()
    ctx.moveTo(x, 0)
    ctx.lineTo(x, height)
    ctx.stroke()

    if (markerDraggable) {
      const gripW = 7
      const gripH = 18
      const gripY = Math.max(24, Math.round(midY - gripH / 2))
      drawRoundedRect(ctx, x - gripW / 2, gripY, gripW, gripH, 3)
      ctx.fillStyle = markerColor
      ctx.fill()
      ctx.fillStyle = CANVAS_THEME.bgInset
      ctx.fillRect(x - 1.5, gripY + 5, 1, gripH - 10)
      ctx.fillRect(x + 0.5, gripY + 5, 1, gripH - 10)
    }

    if (markerLabel) {
      ctx.font = `600 10px ${CANVAS_THEME.fontMono}`
      const text = `${markerLabel} ${formatTime(markerSec)}`
      const tw = ctx.measureText(text).width
      const pillW = tw + 10
      const pillH = 16
      const pillX = clamp(x + 6, 6, Math.max(6, width - pillW - 6))
      drawRoundedRect(ctx, pillX, 5, pillW, pillH, 3)
      ctx.fillStyle = CANVAS_THEME.badgeBg
      ctx.fill()
      ctx.strokeStyle = markerColor
      ctx.lineWidth = 1
      ctx.stroke()
      ctx.fillStyle = CANVAS_THEME.textPrimary
      ctx.textAlign = 'left'
      ctx.textBaseline = 'middle'
      ctx.fillText(text, pillX + 5, 5 + pillH / 2 + 0.5)
    }
    ctx.restore()
  }
}

function drawNormalizedSeries(
  ctx: Canvas2dContext,
  values: readonly number[],
  padX: number,
  plotW: number,
  plotTop: number,
  plotH: number,
  strokeStyle: string,
  lineWidth: number,
  dashed = false,
  fillStyle?: string,
) {
  if (values.length < 2) return
  ctx.save()
  ctx.beginPath()
  const last = values.length - 1
  for (let i = 0; i < values.length; i += 1) {
    const x = padX + (i / last) * plotW
    const y = plotTop + (1 - clamp(values[i], 0, 1)) * plotH
    if (i === 0) ctx.moveTo(x, y)
    else ctx.lineTo(x, y)
  }
  if (fillStyle) {
    ctx.lineTo(padX + plotW, plotTop + plotH)
    ctx.lineTo(padX, plotTop + plotH)
    ctx.closePath()
    ctx.fillStyle = fillStyle
    ctx.fill()
    ctx.beginPath()
    for (let i = 0; i < values.length; i += 1) {
      const x = padX + (i / last) * plotW
      const y = plotTop + (1 - clamp(values[i], 0, 1)) * plotH
      if (i === 0) ctx.moveTo(x, y)
      else ctx.lineTo(x, y)
    }
  }
  if (dashed) ctx.setLineDash([4, 3])
  ctx.strokeStyle = strokeStyle
  ctx.lineWidth = lineWidth
  ctx.lineJoin = 'round'
  ctx.lineCap = 'round'
  ctx.stroke()
  ctx.restore()
}

function drawCurveGrid(
  ctx: Canvas2dContext,
  width: number,
  height: number,
  padX: number,
  plotTop: number,
  plotBottom: number,
) {
  ctx.fillStyle = CANVAS_THEME.bgInset
  ctx.fillRect(0, 0, width, height)

  ctx.strokeStyle = CANVAS_THEME.gridSubtle
  ctx.lineWidth = 1
  const plotH = plotBottom - plotTop
  ctx.beginPath()
  for (const frac of [0.25, 0.5, 0.75]) {
    const y = Math.round(plotTop + frac * plotH) + 0.5
    ctx.moveTo(padX, y)
    ctx.lineTo(width - padX, y)
  }
  ctx.stroke()

  ctx.strokeStyle = CANVAS_THEME.zeroLine
  ctx.beginPath()
  ctx.moveTo(padX, Math.round(plotBottom) + 0.5)
  ctx.lineTo(width - padX, Math.round(plotBottom) + 0.5)
  ctx.stroke()
}

export interface TransitionCurveDrawParams {
  width: number
  height: number
  preview: TransitionPreviewData | null
  emptyLabel: string
}

export function drawTransitionCurves(
  ctx: Canvas2dContext,
  { width, height, preview, emptyLabel }: TransitionCurveDrawParams,
): void {
  const padX = MIX_CURVE_PAD_X
  const topBarH = MIX_CURVE_TOP_BAR_H
  const bottomPad = MIX_CURVE_BOTTOM_PAD
  const plotW = Math.max(1, width - padX * 2)
  const plotTop = topBarH + 4
  const plotBottom = Math.max(plotTop + 20, height - bottomPad)
  const plotH = plotBottom - plotTop

  drawCurveGrid(ctx, width, height, padX, plotTop, plotBottom)

  if (!preview || preview.curveALow.length < 2) {
    ctx.save()
    ctx.font = `500 11px ${CANVAS_THEME.fontUi}`
    ctx.fillStyle = CANVAS_THEME.textMuted
    ctx.textAlign = 'center'
    ctx.textBaseline = 'middle'
    ctx.fillText(emptyLabel, width / 2, (plotTop + plotBottom) / 2)
    ctx.restore()
    return
  }

  drawNormalizedSeries(
    ctx,
    preview.curveALow,
    padX,
    plotW,
    plotTop,
    plotH,
    '#56a0e6',
    2,
    false,
    'rgba(86, 160, 230, 0.10)',
  )
  drawNormalizedSeries(
    ctx,
    preview.curveAMidHigh,
    padX,
    plotW,
    plotTop,
    plotH,
    'rgba(86, 160, 230, 0.72)',
    1.35,
    true,
  )
  drawNormalizedSeries(
    ctx,
    preview.curveBLow,
    padX,
    plotW,
    plotTop,
    plotH,
    '#e89d3e',
    2,
    false,
    'rgba(232, 157, 62, 0.10)',
  )
  drawNormalizedSeries(
    ctx,
    preview.curveBMidHigh,
    padX,
    plotW,
    plotTop,
    plotH,
    'rgba(232, 157, 62, 0.72)',
    1.35,
    true,
  )

  const spanText = `${formatTime(preview.transitionStartSec)} -> ${formatTime(preview.transitionEndSec)}`
  ctx.save()
  ctx.font = `500 10.5px ${CANVAS_THEME.fontMono}`
  const tw = ctx.measureText(spanText).width
  const pillW = tw + 14
  const pillX = clamp((width - pillW) / 2, 8, Math.max(8, width - pillW - 8))
  drawRoundedRect(ctx, pillX, 4, pillW, 17, 4)
  ctx.fillStyle = CANVAS_THEME.pillBg
  ctx.fill()
  ctx.strokeStyle = CANVAS_THEME.pillBorder
  ctx.lineWidth = 1
  ctx.stroke()
  ctx.fillStyle = CANVAS_THEME.textPrimary
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  ctx.fillText(spanText, pillX + pillW / 2, 13)
  ctx.restore()
}
