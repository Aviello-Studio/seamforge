import type { MashupPreviewData, TransitionPreviewData } from '../api/types'
import { type Canvas2dContext, drawPeakBars, drawRoundedRect } from './canvas'
import { clamp, formatTime } from './format'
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
  waveColor: string
  fadeZone?: { startSec: number; endSec: number; color: string } | null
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
    waveColor,
    fadeZone = null,
  }: CompactDeckDrawParams,
): void {
  const padX = 10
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
    ctx.lineWidth = 1.5
    ctx.beginPath()
    ctx.moveTo(x, 0)
    ctx.lineTo(x, height)
    ctx.stroke()

    if (markerLabel) {
      ctx.font = `600 10px ${CANVAS_THEME.fontMono}`
      const text = `${markerLabel} ${formatTime(markerSec)}`
      const tw = ctx.measureText(text).width
      const pillW = tw + 10
      const pillH = 16
      const pillX = clamp(x + 4, 6, Math.max(6, width - pillW - 6))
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
  const padX = 14
  const topBarH = 22
  const bottomPad = 14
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

export interface MashupCurveDrawParams {
  width: number
  height: number
  preview: MashupPreviewData | null
  emptyLabel: string
}

export function drawMashupCurves(
  ctx: Canvas2dContext,
  { width, height, preview, emptyLabel }: MashupCurveDrawParams,
): void {
  const padX = 14
  const topBarH = 22
  const bottomPad = 14
  const plotW = Math.max(1, width - padX * 2)
  const plotTop = topBarH + 4
  const plotBottom = Math.max(plotTop + 20, height - bottomPad)
  const plotH = plotBottom - plotTop

  drawCurveGrid(ctx, width, height, padX, plotTop, plotBottom)

  if (!preview || preview.energyA.length < 2) {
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
    preview.energyA,
    padX,
    plotW,
    plotTop,
    plotH,
    '#56a0e6',
    1.8,
    false,
    'rgba(86, 160, 230, 0.13)',
  )
  drawNormalizedSeries(
    ctx,
    preview.energyB,
    padX,
    plotW,
    plotTop,
    plotH,
    '#e89d3e',
    1.8,
    false,
    'rgba(232, 157, 62, 0.13)',
  )
  drawNormalizedSeries(
    ctx,
    preview.duckingCurve,
    padX,
    plotW,
    plotTop,
    plotH,
    '#4bc48b',
    1.6,
    true,
  )

  const pillText = `${preview.effectiveBpm.toFixed(1)} BPM · ${formatTime(preview.totalDurationSec)}`
  ctx.save()
  ctx.font = `500 10.5px ${CANVAS_THEME.fontMono}`
  const tw = ctx.measureText(pillText).width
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
  ctx.fillText(pillText, pillX + pillW / 2, 13)
  ctx.restore()
}
