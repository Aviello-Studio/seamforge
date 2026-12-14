import type { CrossfadeCurve, SeamPreviewData } from '../api/types'
import { computeCrossfadeGuideGain } from './analysis'
import { drawRoundedRect } from './canvas'
import { clamp } from './format'
import { CANVAS_THEME } from './theme'

export interface SeamScopeDrawParams {
  width: number
  height: number
  preview: SeamPreviewData | null
  clampedCrossfade: number
  curve: CrossfadeCurve
  crossfadeLabel: string
  unitMs: string
  legendTail: string
  legendHead: string
}

function drawWaveRegionFill(
  ctx: CanvasRenderingContext2D,
  samples: number[],
  padX: number,
  plotW: number,
  midY: number,
  halfH: number,
  amplitudeScale: number,
  fillStyle: CanvasGradient | string,
) {
  if (samples.length < 2) return
  ctx.save()
  ctx.beginPath()
  const lastIdx = samples.length - 1
  ctx.moveTo(padX, midY)
  for (let i = 0; i < samples.length; i += 1) {
    const x = padX + (i / lastIdx) * plotW
    const y = midY - clamp(samples[i] * amplitudeScale, -1, 1) * halfH
    ctx.lineTo(x, y)
  }
  ctx.lineTo(padX + plotW, midY)
  ctx.closePath()
  ctx.fillStyle = fillStyle
  ctx.fill()
  ctx.restore()
}

function drawPolyline(
  ctx: CanvasRenderingContext2D,
  samples: number[],
  padX: number,
  plotW: number,
  midY: number,
  halfH: number,
  amplitudeScale: number,
  strokeStyle: CanvasGradient | string,
  lineWidth: number,
  glowColor?: string,
) {
  if (samples.length < 2) return
  ctx.save()
  ctx.beginPath()
  ctx.strokeStyle = strokeStyle
  ctx.lineWidth = lineWidth
  ctx.lineJoin = 'round'
  ctx.lineCap = 'round'
  if (glowColor) {
    ctx.shadowColor = glowColor
    ctx.shadowBlur = 7
  }

  const lastIdx = samples.length - 1
  for (let i = 0; i < samples.length; i += 1) {
    const x = padX + (i / lastIdx) * plotW
    const y = midY - clamp(samples[i] * amplitudeScale, -1, 1) * halfH
    if (i === 0) ctx.moveTo(x, y)
    else ctx.lineTo(x, y)
  }
  ctx.stroke()
  ctx.restore()
}

function drawCrossfadeGuides(
  ctx: CanvasRenderingContext2D,
  fadeStartX: number,
  fadeEndX: number,
  plotTop: number,
  plotBottom: number,
  curve: CrossfadeCurve,
) {
  const span = fadeEndX - fadeStartX
  if (span < 12) return
  const steps = Math.max(16, Math.min(48, Math.round(span / 4)))
  const height = plotBottom - plotTop

  const drawCurve = (incoming: boolean, color: string) => {
    ctx.save()
    ctx.beginPath()
    ctx.strokeStyle = color
    ctx.lineWidth = 1.25
    ctx.setLineDash([4, 4])
    for (let i = 0; i <= steps; i += 1) {
      const u = i / steps
      const gain = computeCrossfadeGuideGain(u, curve, incoming)
      const x = fadeStartX + u * span
      const y = plotBottom - gain * height
      if (i === 0) ctx.moveTo(x, y)
      else ctx.lineTo(x, y)
    }
    ctx.stroke()
    ctx.restore()
  }

  drawCurve(false, CANVAS_THEME.tailGuide)
  drawCurve(true, CANVAS_THEME.headGuide)
}

function drawCanvasPill(
  ctx: CanvasRenderingContext2D,
  text: string,
  centerX: number,
  topY: number,
  canvasWidth: number,
  bgColor: string,
  borderColor: string,
  textColor: string,
): { left: number; right: number } {
  ctx.save()
  ctx.font = `600 10.5px ${CANVAS_THEME.fontUi}`
  const textW = ctx.measureText(text).width
  const padX = 7
  const pillW = textW + padX * 2
  const pillH = 18
  const minX = 8
  const maxX = Math.max(minX, canvasWidth - pillW - 8)
  const x = clamp(centerX - pillW / 2, minX, maxX)

  drawRoundedRect(ctx, x, topY, pillW, pillH, 9)
  ctx.fillStyle = bgColor
  ctx.fill()
  ctx.strokeStyle = borderColor
  ctx.lineWidth = 1
  ctx.stroke()

  ctx.fillStyle = textColor
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  ctx.fillText(text, x + pillW / 2, topY + pillH / 2 + 0.5)
  ctx.restore()
  return { left: x, right: x + pillW }
}

export function drawSeamScope(
  ctx: CanvasRenderingContext2D,
  {
    width,
    height,
    preview,
    clampedCrossfade,
    curve,
    crossfadeLabel,
    unitMs,
    legendTail,
    legendHead,
  }: SeamScopeDrawParams,
): void {
  const padX = 14
  const topBarH = 26
  const bottomPad = 14
  const plotW = Math.max(1, width - padX * 2)
  const plotTop = topBarH + 4
  const plotBottom = Math.max(plotTop + 20, height - bottomPad)
  const midY = (plotTop + plotBottom) / 2
  const halfH = Math.max(10, (plotBottom - plotTop) / 2 - 4)

  const bgGrad = ctx.createLinearGradient(0, 0, 0, height)
  bgGrad.addColorStop(0, CANVAS_THEME.bgInset)
  bgGrad.addColorStop(0.55, CANVAS_THEME.bgWellMid)
  bgGrad.addColorStop(1, CANVAS_THEME.bgInset)
  ctx.fillStyle = bgGrad
  ctx.fillRect(0, 0, width, height)

  ctx.strokeStyle = CANVAS_THEME.gridSubtle
  ctx.lineWidth = 1
  ctx.beginPath()
  ctx.moveTo(padX, midY - halfH * 0.55)
  ctx.lineTo(width - padX, midY - halfH * 0.55)
  ctx.moveTo(padX, midY + halfH * 0.55)
  ctx.lineTo(width - padX, midY + halfH * 0.55)
  ctx.stroke()

  ctx.strokeStyle = CANVAS_THEME.zeroLine
  ctx.beginPath()
  ctx.moveTo(padX, midY)
  ctx.lineTo(width - padX, midY)
  ctx.stroke()

  if (!preview || preview.blended.length < 2) return

  const fadeStartRatio = clamp(preview.crossfadeStartRatio, 0, 1)
  const fadeEndRatio = clamp(preview.crossfadeEndRatio, fadeStartRatio, 1)
  const fadeStartX = padX + fadeStartRatio * plotW
  const fadeEndX = padX + fadeEndRatio * plotW
  const fadeMidX = (fadeStartX + fadeEndX) / 2

  if (fadeStartX > 0) {
    ctx.fillStyle = CANVAS_THEME.tailZoneTint
    ctx.fillRect(0, 0, fadeStartX, height)
  }
  if (fadeEndX < width) {
    ctx.fillStyle = CANVAS_THEME.headZoneTint
    ctx.fillRect(fadeEndX, 0, width - fadeEndX, height)
  }

  if (fadeEndX > fadeStartX) {
    const fadeGrad = ctx.createLinearGradient(fadeStartX, 0, fadeEndX, 0)
    fadeGrad.addColorStop(0, CANVAS_THEME.fadeBandTail)
    fadeGrad.addColorStop(0.5, CANVAS_THEME.fadeBandMid)
    fadeGrad.addColorStop(1, CANVAS_THEME.fadeBandHead)
    ctx.fillStyle = fadeGrad
    ctx.fillRect(fadeStartX, 0, fadeEndX - fadeStartX, height)

    ctx.save()
    ctx.strokeStyle = CANVAS_THEME.tailMarker
    ctx.lineWidth = 1
    ctx.setLineDash([3, 3])
    ctx.beginPath()
    ctx.moveTo(fadeStartX, topBarH)
    ctx.lineTo(fadeStartX, height - 4)
    ctx.stroke()

    ctx.strokeStyle = CANVAS_THEME.headMarker
    ctx.beginPath()
    ctx.moveTo(fadeEndX, topBarH)
    ctx.lineTo(fadeEndX, height - 4)
    ctx.stroke()

    ctx.strokeStyle = CANVAS_THEME.blendedMarker
    ctx.setLineDash([2, 4])
    ctx.beginPath()
    ctx.moveTo(fadeMidX, topBarH + 2)
    ctx.lineTo(fadeMidX, height - 4)
    ctx.stroke()
    ctx.restore()

    drawCrossfadeGuides(ctx, fadeStartX, fadeEndX, plotTop + 4, plotBottom - 4, curve)
  }

  let peakAbs = 0
  for (const series of [preview.tail, preview.head, preview.blended]) {
    for (const s of series) {
      const a = Math.abs(s)
      if (a > peakAbs) peakAbs = a
    }
  }
  const amplitudeScale = peakAbs > 0.001 ? Math.min(3.2, 0.88 / peakAbs) : 1

  const waveFillGrad = ctx.createLinearGradient(padX, 0, padX + plotW, 0)
  waveFillGrad.addColorStop(0, CANVAS_THEME.waveFillTailEdge)
  waveFillGrad.addColorStop(fadeStartRatio, CANVAS_THEME.waveFillTailInner)
  waveFillGrad.addColorStop((fadeStartRatio + fadeEndRatio) * 0.5, CANVAS_THEME.waveFillMid)
  waveFillGrad.addColorStop(fadeEndRatio, CANVAS_THEME.waveFillHeadInner)
  waveFillGrad.addColorStop(1, CANVAS_THEME.waveFillHeadEdge)
  drawWaveRegionFill(ctx, preview.blended, padX, plotW, midY, halfH, amplitudeScale, waveFillGrad)

  if (fadeEndX > fadeStartX + 4) {
    ctx.save()
    ctx.beginPath()
    ctx.rect(fadeStartX, plotTop - 2, fadeEndX - fadeStartX, plotBottom - plotTop + 4)
    ctx.clip()

    const tailFade = ctx.createLinearGradient(fadeStartX, 0, fadeEndX, 0)
    tailFade.addColorStop(0, CANVAS_THEME.tailTraceStart)
    tailFade.addColorStop(1, CANVAS_THEME.tailTraceEnd)
    drawPolyline(ctx, preview.tail, padX, plotW, midY, halfH, amplitudeScale, tailFade, 1.15)

    const headFade = ctx.createLinearGradient(fadeStartX, 0, fadeEndX, 0)
    headFade.addColorStop(0, CANVAS_THEME.headTraceStart)
    headFade.addColorStop(1, CANVAS_THEME.headTraceEnd)
    drawPolyline(ctx, preview.head, padX, plotW, midY, halfH, amplitudeScale, headFade, 1.15)
    ctx.restore()
  }

  const waveStrokeGrad = ctx.createLinearGradient(padX, 0, padX + plotW, 0)
  waveStrokeGrad.addColorStop(0, CANVAS_THEME.seamTail)
  waveStrokeGrad.addColorStop(Math.max(0, fadeStartRatio - 0.02), CANVAS_THEME.seamTail)
  waveStrokeGrad.addColorStop(fadeStartRatio, CANVAS_THEME.seamBlended)
  waveStrokeGrad.addColorStop(fadeEndRatio, CANVAS_THEME.seamBlended)
  waveStrokeGrad.addColorStop(Math.min(1, fadeEndRatio + 0.02), CANVAS_THEME.seamHead)
  waveStrokeGrad.addColorStop(1, CANVAS_THEME.seamHead)

  drawPolyline(
    ctx,
    preview.blended,
    padX,
    plotW,
    midY,
    halfH,
    amplitudeScale,
    waveStrokeGrad,
    2.1,
    CANVAS_THEME.blendedGlow,
  )

  const crossfadePillText = `${crossfadeLabel} · ${clampedCrossfade} ${unitMs}`
  const pill = drawCanvasPill(
    ctx,
    crossfadePillText,
    fadeMidX,
    6,
    width,
    CANVAS_THEME.pillBg,
    CANVAS_THEME.pillBorder,
    CANVAS_THEME.textPrimary,
  )

  ctx.save()
  ctx.font = `600 10px ${CANVAS_THEME.fontUi}`
  ctx.textBaseline = 'middle'

  const leftW = ctx.measureText(legendTail).width
  if (pill.left > leftW + 18) {
    ctx.fillStyle = CANVAS_THEME.tailLegend
    ctx.textAlign = 'left'
    ctx.fillText(legendTail, 10, 15)
  }

  const rightW = ctx.measureText(legendHead).width
  if (width - pill.right > rightW + 18) {
    ctx.fillStyle = CANVAS_THEME.headLegend
    ctx.textAlign = 'right'
    ctx.fillText(legendHead, width - 10, 15)
  }
  ctx.restore()
}
