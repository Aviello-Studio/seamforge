import { memo, useCallback, useEffect, useRef } from 'react'
import { type Canvas2dContext, prepareCanvas2d } from '../lib/canvas'
import { useElementSize, useRafCoalesced } from '../lib/dom'
import { drawCurveScopeOverlay, MIX_CURVE_PAD_X } from '../lib/mixOverlayDraw'
import { type PlayheadStore, usePlayheadSubscription } from '../lib/playheadStore'
import { usePointerScrub } from '../lib/usePointerScrub'

export interface MixCurveScopeProps {
  ariaLabel: string
  draw: (ctx: Canvas2dContext, width: number, height: number) => void
  playheadStore?: PlayheadStore
  getProgress?: (mixPosSec: number) => number | null
  onSeekProgress?: (progress: number) => void
  seekDisabled?: boolean
}

export const MixCurveScope = memo(function MixCurveScope({
  ariaLabel,
  draw,
  playheadStore,
  getProgress,
  onSeekProgress,
  seekDisabled = false,
}: MixCurveScopeProps) {
  const wrapRef = useRef<HTMLDivElement | null>(null)
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const overlayRef = useRef<HTMLCanvasElement | null>(null)
  const hoverProgressRef = useRef<number | null>(null)
  const size = useElementSize(wrapRef)
  const canSeek = Boolean(onSeekProgress) && !seekDisabled

  useEffect(() => {
    const ctx = prepareCanvas2d(canvasRef.current, size.width, size.height)
    if (ctx) draw(ctx, size.width, size.height)
  }, [draw, size])

  const drawOverlay = useCallback(() => {
    const ctx = prepareCanvas2d(overlayRef.current, size.width, size.height)
    if (!ctx) return
    const pos = playheadStore ? playheadStore.get().positionSec : 0
    const progress = playheadStore && getProgress ? getProgress(pos) : null
    drawCurveScopeOverlay(ctx, {
      width: size.width,
      height: size.height,
      progress,
      hoverProgress: canSeek ? hoverProgressRef.current : null,
    })
  }, [canSeek, getProgress, playheadStore, size.dpr, size.height, size.width])

  const scheduleOverlay = useRafCoalesced(drawOverlay)
  useEffect(() => {
    scheduleOverlay()
  }, [drawOverlay, scheduleOverlay])
  usePlayheadSubscription(playheadStore ?? null, scheduleOverlay)

  const scrubHandlers = usePointerScrub({
    enabled: canSeek,
    padX: MIX_CURVE_PAD_X,
    scale: 1,
    onHoverChange: (val) => {
      hoverProgressRef.current = val
      scheduleOverlay()
    },
    onSeek: onSeekProgress,
  })

  return (
    <div className="seam-scope">
      <div
        className={`seam-scope-canvas-wrap ${canSeek ? 'is-seekable' : ''}`}
        ref={wrapRef}
        {...scrubHandlers}
      >
        <canvas ref={canvasRef} className="seam-scope-canvas" role="img" aria-label={ariaLabel} />
        <canvas ref={overlayRef} className="mix-deck-overlay" aria-hidden="true" />
      </div>
    </div>
  )
})
