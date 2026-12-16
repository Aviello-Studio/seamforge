import { clamp, formatTime } from './format'
import { CANVAS_THEME } from './theme'

export function prepareCanvas2d(
  canvas: HTMLCanvasElement | null,
  width: number,
  height: number,
): CanvasRenderingContext2D | null {
  if (!canvas || width <= 0 || height <= 0) return null
  const dpr = Math.min(window.devicePixelRatio || 1, 2)
  const targetW = Math.round(width * dpr)
  const targetH = Math.round(height * dpr)
  if (canvas.width !== targetW || canvas.height !== targetH) {
    canvas.width = targetW
    canvas.height = targetH
  }
  const ctx = canvas.getContext('2d')
  if (!ctx) return null
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  return ctx
}

export type PeakBarsContext = Pick<
  CanvasRenderingContext2D,
  'beginPath' | 'rect' | 'fill' | 'fillStyle'
>

export type Canvas2dContext = Pick<
  CanvasRenderingContext2D,
  | 'beginPath'
  | 'closePath'
  | 'moveTo'
  | 'lineTo'
  | 'rect'
  | 'roundRect'
  | 'clip'
  | 'fill'
  | 'stroke'
  | 'fillRect'
  | 'clearRect'
  | 'save'
  | 'restore'
  | 'setLineDash'
  | 'fillText'
  | 'measureText'
  | 'createLinearGradient'
  | 'fillStyle'
  | 'strokeStyle'
  | 'lineWidth'
  | 'lineJoin'
  | 'lineCap'
  | 'font'
  | 'textAlign'
  | 'textBaseline'
>

export function drawRoundedRect(
  ctx: Pick<CanvasRenderingContext2D, 'beginPath' | 'roundRect'>,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
) {
  const radius = Math.min(r, w / 2, h / 2)
  ctx.beginPath()
  ctx.roundRect(x, y, w, h, radius)
}

export interface PeakBarsOptions {
  peaks: readonly [number, number][]
  plotLeft: number
  plotWidth: number
  midY: number
  halfH: number
  totalDuration: number
  viewStart: number
  viewDuration: number
  activeStart: number
  activeEnd: number
  activeFill: string | CanvasGradient
  inactiveFill: string
}

export function drawPeakBars(ctx: PeakBarsContext, opts: PeakBarsOptions) {
  const {
    peaks,
    plotLeft,
    plotWidth,
    midY,
    halfH,
    totalDuration,
    viewStart,
    viewDuration,
    activeStart,
    activeEnd,
    activeFill,
    inactiveFill,
  } = opts
  const peakCount = peaks.length
  if (peakCount === 0 || plotWidth <= 0 || totalDuration <= 0 || viewDuration <= 0) return

  const midTime = (iPx: number) => viewStart + ((iPx + 0.5) / plotWidth) * viewDuration

  let firstActive = plotWidth
  let endActive = plotWidth
  if (activeEnd >= activeStart) {
    firstActive = clamp(
      Math.ceil(((activeStart - viewStart) / viewDuration) * plotWidth - 0.5),
      0,
      plotWidth,
    )
    while (firstActive > 0 && midTime(firstActive - 1) >= activeStart) firstActive -= 1
    while (firstActive < plotWidth && midTime(firstActive) < activeStart) firstActive += 1

    endActive = clamp(
      Math.floor(((activeEnd - viewStart) / viewDuration) * plotWidth - 0.5) + 1,
      firstActive,
      plotWidth,
    )
    while (endActive < plotWidth && midTime(endActive) <= activeEnd) endActive += 1
    while (endActive > firstActive && midTime(endActive - 1) > activeEnd) endActive -= 1
  }

  const addPeakRect = (iPx: number) => {
    const t0 = viewStart + (iPx / plotWidth) * viewDuration
    const t1 = viewStart + ((iPx + 1) / plotWidth) * viewDuration
    const idx0 = clamp(Math.floor((t0 / totalDuration) * peakCount), 0, peakCount - 1)
    const idx1 = clamp(Math.ceil((t1 / totalDuration) * peakCount), idx0 + 1, peakCount)

    let minVal = 1
    let maxVal = -1
    for (let i = idx0; i < idx1; i += 1) {
      const [lo, hi] = peaks[i]
      if (lo < minVal) minVal = lo
      if (hi > maxVal) maxVal = hi
    }
    if (minVal > maxVal) {
      minVal = 0
      maxVal = 0
    }

    const yHi = midY - clamp(maxVal, -1, 1) * halfH
    const yLo = midY - clamp(minVal, -1, 1) * halfH
    ctx.rect(plotLeft + iPx, yHi, 1, Math.max(1, yLo - yHi))
  }

  if (firstActive > 0 || endActive < plotWidth) {
    ctx.beginPath()
    for (let iPx = 0; iPx < firstActive; iPx += 1) addPeakRect(iPx)
    for (let iPx = endActive; iPx < plotWidth; iPx += 1) addPeakRect(iPx)
    ctx.fillStyle = inactiveFill
    ctx.fill()
  }

  if (endActive > firstActive) {
    ctx.beginPath()
    for (let iPx = firstActive; iPx < endActive; iPx += 1) addPeakRect(iPx)
    ctx.fillStyle = activeFill
    ctx.fill()
  }
}

export interface TimecodeBadgesOptions {
  width: number
  badgeY: number
  offsetX: number
  startSec: number
  endSec: number
  startX: number
  endX: number
  startBorderColor?: string
  endBorderColor?: string
}

export function drawTimecodeBadges(ctx: CanvasRenderingContext2D, opts: TimecodeBadgesOptions) {
  const {
    width,
    badgeY,
    offsetX,
    startSec,
    endSec,
    startX,
    endX,
    startBorderColor = CANVAS_THEME.badgeBorder,
    endBorderColor = CANVAS_THEME.badgeBorder,
  } = opts
  const padX = 6
  const badgeH = 17
  const gap = 4

  ctx.font = `500 10px ${CANVAS_THEME.fontMono}`
  const startLabel = formatTime(startSec)
  const endLabel = formatTime(endSec)
  const startW = Math.ceil(ctx.measureText(startLabel).width) + padX * 2
  const endW = Math.ceil(ctx.measureText(endLabel).width) + padX * 2

  const showStart = startX >= -20 && startX <= width + 20
  const showEnd = endX >= -20 && endX <= width + 20

  const maxStartX = Math.max(gap, width - startW - gap)
  const maxEndX = Math.max(gap, width - endW - gap)
  let startBadgeX = clamp(startX + offsetX, gap, maxStartX)
  let endBadgeX = clamp(endX - endW - offsetX, gap, maxEndX)

  if (showStart && showEnd && startBadgeX + startW + gap > endBadgeX) {
    const overlap = startBadgeX + startW + gap - endBadgeX
    startBadgeX = clamp(startBadgeX - overlap / 2, gap, maxStartX)
    endBadgeX = clamp(startBadgeX + startW + gap, gap, maxEndX)
    if (startBadgeX + startW + gap > endBadgeX) {
      startBadgeX = clamp(endBadgeX - startW - gap, gap, maxStartX)
    }
  }

  const drawBadge = (x: number, w: number, text: string, borderColor: string) => {
    drawRoundedRect(ctx, x, badgeY, w, badgeH, 3)
    ctx.fillStyle = CANVAS_THEME.badgeBg
    ctx.fill()
    ctx.strokeStyle = borderColor
    ctx.lineWidth = 1
    ctx.stroke()

    ctx.fillStyle = CANVAS_THEME.textPrimary
    ctx.textAlign = 'left'
    ctx.textBaseline = 'middle'
    ctx.fillText(text, x + padX, badgeY + badgeH / 2 + 0.5)
  }

  if (showStart) drawBadge(startBadgeX, startW, startLabel, startBorderColor)
  if (showEnd) drawBadge(endBadgeX, endW, endLabel, endBorderColor)
}

export interface BoundaryHandleOptions {
  x: number
  width: number
  lineBottom: number
  lineWidth: number
  pillY: number
  pillHeight: number
  pillRadius: number
  gripInsetY: number
  color?: string
}

export function drawBoundaryHandle(ctx: CanvasRenderingContext2D, opts: BoundaryHandleOptions) {
  const {
    x,
    width,
    lineBottom,
    lineWidth,
    pillY,
    pillHeight,
    pillRadius,
    gripInsetY,
    color = CANVAS_THEME.accent,
  } = opts
  if (x < -12 || x > width + 12) return

  const crispX = Math.round(x) + 0.5
  ctx.strokeStyle = color
  ctx.lineWidth = lineWidth
  ctx.beginPath()
  ctx.moveTo(crispX, 0)
  ctx.lineTo(crispX, lineBottom)
  ctx.stroke()

  const pillW = 9
  const pillX = clamp(x - pillW / 2, 0.5, width - pillW - 0.5)
  drawRoundedRect(ctx, pillX, pillY, pillW, pillHeight, pillRadius)
  ctx.fillStyle = color
  ctx.fill()

  ctx.strokeStyle = CANVAS_THEME.accentInk
  ctx.lineWidth = 1.2
  ctx.beginPath()
  ctx.moveTo(pillX + pillW / 2, pillY + gripInsetY)
  ctx.lineTo(pillX + pillW / 2, pillY + pillHeight - gripInsetY)
  ctx.stroke()
}
