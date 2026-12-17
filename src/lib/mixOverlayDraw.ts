import { type Canvas2dContext, drawRoundedRect } from './canvas'
import { clamp, formatTime } from './format'
import { CANVAS_THEME } from './theme'

export const MIX_DECK_PAD_X = 10
export const MIX_CURVE_PAD_X = 14
export const MIX_CURVE_TOP_BAR_H = 22
export const MIX_CURVE_BOTTOM_PAD = 14

export interface CompactDeckMarkerHighlight {
  sec: number
  color: string
  label?: string
  draggable?: boolean
}

export interface CompactDeckOverlayParams {
  width: number
  height: number
  duration: number
  playheadSec: number | null
  hoverSec: number | null
  markerHighlight?: CompactDeckMarkerHighlight | null
}

export function drawCompactDeckOverlay(
  ctx: Canvas2dContext,
  {
    width,
    height,
    duration,
    playheadSec,
    hoverSec,
    markerHighlight = null,
  }: CompactDeckOverlayParams,
): void {
  ctx.clearRect(0, 0, width, height)
  if (width <= 0 || height <= 0 || duration <= 0) return

  const padX = MIX_DECK_PAD_X
  const plotW = Math.max(1, width - padX * 2)

  if (markerHighlight !== null && Number.isFinite(markerHighlight.sec)) {
    const mx = Math.round(padX + clamp(markerHighlight.sec / duration, 0, 1) * plotW) + 0.5
    const midY = height / 2
    ctx.save()
    ctx.strokeStyle = 'rgba(247, 249, 252, 0.22)'
    ctx.lineWidth = 6
    ctx.beginPath()
    ctx.moveTo(mx, 0)
    ctx.lineTo(mx, height)
    ctx.stroke()

    ctx.strokeStyle = markerHighlight.color
    ctx.lineWidth = 2.2
    ctx.beginPath()
    ctx.moveTo(mx, 0)
    ctx.lineTo(mx, height)
    ctx.stroke()

    if (markerHighlight.draggable) {
      const gripW = 9
      const gripH = 18
      const gripY = Math.max(24, Math.round(midY - gripH / 2))
      drawRoundedRect(ctx, mx - gripW / 2, gripY, gripW, gripH, 3)
      ctx.fillStyle = markerHighlight.color
      ctx.fill()
      ctx.fillStyle = CANVAS_THEME.bgInset
      ctx.fillRect(mx - 1.5, gripY + 5, 1, gripH - 10)
      ctx.fillRect(mx + 0.5, gripY + 5, 1, gripH - 10)
    }

    if (markerHighlight.label) {
      ctx.font = `600 10px ${CANVAS_THEME.fontMono}`
      const text = `${markerHighlight.label} ${formatTime(markerHighlight.sec)}`
      const tw = ctx.measureText(text).width
      const pillW = tw + 10
      const pillH = 16
      const pillX = clamp(mx + 6, 6, Math.max(6, width - pillW - 6))
      drawRoundedRect(ctx, pillX, 5, pillW, pillH, 3)
      ctx.fillStyle = CANVAS_THEME.badgeBg
      ctx.fill()
      ctx.strokeStyle = '#f7f9fc'
      ctx.lineWidth = 1.25
      ctx.stroke()
      ctx.fillStyle = CANVAS_THEME.textPrimary
      ctx.textAlign = 'left'
      ctx.textBaseline = 'middle'
      ctx.fillText(text, pillX + 5, 5 + pillH / 2 + 0.5)
    }
    ctx.restore()
  }

  if (hoverSec !== null && Number.isFinite(hoverSec)) {
    const hx = Math.round(padX + clamp(hoverSec / duration, 0, 1) * plotW) + 0.5
    ctx.save()
    ctx.strokeStyle = 'rgba(247, 249, 252, 0.36)'
    ctx.lineWidth = 1
    ctx.setLineDash([3, 3])
    ctx.beginPath()
    ctx.moveTo(hx, 0)
    ctx.lineTo(hx, height)
    ctx.stroke()
    ctx.setLineDash([])

    ctx.font = `500 9.5px ${CANVAS_THEME.fontMono}`
    const label = formatTime(hoverSec)
    const tw = ctx.measureText(label).width
    const pillW = tw + 8
    const pillH = 14
    const pillX = clamp(hx + 5, 6, Math.max(6, width - pillW - 6))
    const pillY = Math.max(4, height - pillH - 4)
    drawRoundedRect(ctx, pillX, pillY, pillW, pillH, 3)
    ctx.fillStyle = 'rgba(13, 16, 22, 0.88)'
    ctx.fill()
    ctx.strokeStyle = 'rgba(247, 249, 252, 0.22)'
    ctx.lineWidth = 1
    ctx.stroke()
    ctx.fillStyle = CANVAS_THEME.textPrimary
    ctx.textAlign = 'left'
    ctx.textBaseline = 'middle'
    ctx.fillText(label, pillX + 4, pillY + pillH / 2 + 0.5)
    ctx.restore()
  }

  if (playheadSec !== null && Number.isFinite(playheadSec)) {
    const px = Math.round(padX + clamp(playheadSec / duration, 0, 1) * plotW) + 0.5
    ctx.save()
    ctx.strokeStyle = 'rgba(247, 249, 252, 0.16)'
    ctx.lineWidth = 4
    ctx.beginPath()
    ctx.moveTo(px, 0)
    ctx.lineTo(px, height)
    ctx.stroke()

    ctx.strokeStyle = '#f7f9fc'
    ctx.lineWidth = 1.5
    ctx.beginPath()
    ctx.moveTo(px, 0)
    ctx.lineTo(px, height)
    ctx.stroke()

    ctx.fillStyle = '#f7f9fc'
    ctx.beginPath()
    ctx.moveTo(px - 4.5, 0)
    ctx.lineTo(px + 4.5, 0)
    ctx.lineTo(px, 6)
    ctx.closePath()
    ctx.fill()
    ctx.restore()
  }
}

export interface CurveScopeOverlayParams {
  width: number
  height: number
  progress: number | null
  hoverProgress: number | null
}

export function drawCurveScopeOverlay(
  ctx: Canvas2dContext,
  { width, height, progress, hoverProgress }: CurveScopeOverlayParams,
): void {
  ctx.clearRect(0, 0, width, height)
  if (width <= 0 || height <= 0) return

  const padX = MIX_CURVE_PAD_X
  const plotTop = MIX_CURVE_TOP_BAR_H + 4
  const plotBottom = Math.max(plotTop + 20, height - MIX_CURVE_BOTTOM_PAD)
  const plotW = Math.max(1, width - padX * 2)

  if (hoverProgress !== null && Number.isFinite(hoverProgress)) {
    const hx = Math.round(padX + clamp(hoverProgress, 0, 1) * plotW) + 0.5
    ctx.save()
    ctx.strokeStyle = 'rgba(247, 249, 252, 0.34)'
    ctx.lineWidth = 1
    ctx.setLineDash([3, 3])
    ctx.beginPath()
    ctx.moveTo(hx, plotTop)
    ctx.lineTo(hx, plotBottom)
    ctx.stroke()
    ctx.restore()
  }

  if (progress !== null && Number.isFinite(progress)) {
    const px = Math.round(padX + clamp(progress, 0, 1) * plotW) + 0.5
    ctx.save()
    ctx.strokeStyle = 'rgba(247, 249, 252, 0.16)'
    ctx.lineWidth = 4
    ctx.beginPath()
    ctx.moveTo(px, plotTop)
    ctx.lineTo(px, plotBottom)
    ctx.stroke()

    ctx.strokeStyle = '#f7f9fc'
    ctx.lineWidth = 1.5
    ctx.beginPath()
    ctx.moveTo(px, plotTop)
    ctx.lineTo(px, plotBottom)
    ctx.stroke()

    ctx.fillStyle = '#f7f9fc'
    ctx.beginPath()
    ctx.moveTo(px - 4, plotTop)
    ctx.lineTo(px + 4, plotTop)
    ctx.lineTo(px, plotTop + 5)
    ctx.closePath()
    ctx.fill()
    ctx.restore()
  }
}
