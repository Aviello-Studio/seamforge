import type React from 'react'
import { useCallback, useEffect, useRef } from 'react'
import { MIN_LOOP_GAP_SEC } from './analysis'
import { clamp } from './format'
import { PAD_X, TOP_BAR_H } from './waveformDraw'

const HANDLE_HIT_PX = 10
// Movement beyond this pixel threshold turns a plain seek click into a region selection drag.
const SELECT_THRESHOLD_PX = 4

type DragMode = 'start' | 'end' | 'move' | 'seek' | 'select' | null

interface DragState {
  mode: DragMode
  pointerId: number
  rectLeft: number
  rectWidth: number
  originX: number
  originStart: number
  originEnd: number
  originTime: number
  lastBounds: [number, number] | null
}

interface PanDragState {
  pointerId: number
  rectWidth: number
  originX: number
  originViewStart: number
}

export interface SelectBand {
  from: number
  to: number
}

export interface UseWaveformDragParams {
  duration: number
  safeDuration: number
  start: number
  end: number
  zoom: number
  clampedViewStart: number
  viewDuration: number
  maxViewStart: number
  stageWidth: number
  disabled: boolean
  stageRef: React.RefObject<HTMLDivElement | null>
  panbarRef: React.RefObject<HTMLDivElement | null>
  selectBandRef: React.MutableRefObject<SelectBand | null>
  timeToX: (timeSec: number, width?: number) => number
  xToTimeAt: (px: number, width: number) => number
  drawOverlay: () => void
  setViewStart: React.Dispatch<React.SetStateAction<number>>
  onChangeBounds: (nextStart: number, nextEnd: number) => void
  onCommitBounds?: (nextStart: number, nextEnd: number) => void
  onSeek: (timeSec: number) => void
}

export function useWaveformDrag({
  duration,
  safeDuration,
  start,
  end,
  zoom,
  clampedViewStart,
  viewDuration,
  maxViewStart,
  stageWidth,
  disabled,
  stageRef,
  panbarRef,
  selectBandRef,
  timeToX,
  xToTimeAt,
  drawOverlay,
  setViewStart,
  onChangeBounds,
  onCommitBounds,
  onSeek,
}: UseWaveformDragParams) {
  const cursorRef = useRef<string>('crosshair')
  const dragRef = useRef<DragState | null>(null)
  const panDragRef = useRef<PanDragState | null>(null)
  const boundsRafRef = useRef<number | null>(null)
  const pendingBoundsRef = useRef<[number, number] | null>(null)
  const panRafRef = useRef<number | null>(null)
  const pendingPanViewStartRef = useRef<number | null>(null)
  const onChangeBoundsRef = useRef(onChangeBounds)
  const setViewStartRef = useRef(setViewStart)

  useEffect(() => {
    onChangeBoundsRef.current = onChangeBounds
    setViewStartRef.current = setViewStart
  }, [onChangeBounds, setViewStart])

  const cancelPendingBoundsRaf = useCallback(() => {
    if (boundsRafRef.current !== null) {
      window.cancelAnimationFrame(boundsRafRef.current)
      boundsRafRef.current = null
    }
    pendingBoundsRef.current = null
  }, [])

  const flushPendingBounds = useCallback(() => {
    boundsRafRef.current = null
    const next = pendingBoundsRef.current
    if (!next) return
    pendingBoundsRef.current = null
    onChangeBoundsRef.current(next[0], next[1])
  }, [])

  const scheduleBoundsUpdate = useCallback(
    (nextStart: number, nextEnd: number) => {
      pendingBoundsRef.current = [nextStart, nextEnd]
      if (boundsRafRef.current !== null) return
      if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') {
        flushPendingBounds()
        return
      }
      boundsRafRef.current = window.requestAnimationFrame(flushPendingBounds)
    },
    [flushPendingBounds],
  )

  const cancelPendingPanRaf = useCallback(() => {
    if (panRafRef.current !== null) {
      window.cancelAnimationFrame(panRafRef.current)
      panRafRef.current = null
    }
    pendingPanViewStartRef.current = null
  }, [])

  const flushPendingPan = useCallback(() => {
    panRafRef.current = null
    const next = pendingPanViewStartRef.current
    if (next === null) return
    pendingPanViewStartRef.current = null
    setViewStartRef.current(next)
  }, [])

  const schedulePanUpdate = useCallback(
    (nextViewStart: number) => {
      pendingPanViewStartRef.current = nextViewStart
      if (panRafRef.current !== null) return
      if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') {
        flushPendingPan()
        return
      }
      panRafRef.current = window.requestAnimationFrame(flushPendingPan)
    },
    [flushPendingPan],
  )

  const setCursor = useCallback(
    (next: string) => {
      if (cursorRef.current === next && stageRef.current?.style.cursor === next) return
      cursorRef.current = next
      if (stageRef.current) {
        stageRef.current.style.cursor = next
      }
    },
    [stageRef],
  )

  useEffect(() => {
    const stage = stageRef.current
    if (stage) {
      stage.style.cursor = cursorRef.current
    }
    return () => {
      if (stage) {
        stage.style.cursor = ''
      }
      cancelPendingBoundsRaf()
      cancelPendingPanRaf()
      cursorRef.current = 'crosshair'
      dragRef.current = null
      panDragRef.current = null
      selectBandRef.current = null
    }
  }, [cancelPendingBoundsRaf, cancelPendingPanRaf, selectBandRef, stageRef])

  useEffect(() => {
    if (disabled && !dragRef.current) {
      setCursor('crosshair')
    }
  }, [disabled, setCursor])

  const handlePointerLeave = () => {
    if (!dragRef.current) {
      setCursor('crosshair')
    }
  }

  const hitTestMode = (x: number, y: number, width: number): DragMode => {
    const startX = timeToX(start, width)
    const endX = timeToX(end, width)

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
    const width = rect.width > 0 ? rect.width : stageWidth
    const x = event.clientX - rect.left
    const y = event.clientY - rect.top
    const mode = hitTestMode(x, y, width)
    if (!mode) return

    const originTime = clamp(xToTimeAt(x, width), 0, duration)
    event.currentTarget.setPointerCapture(event.pointerId)
    dragRef.current = {
      mode,
      pointerId: event.pointerId,
      rectLeft: rect.left,
      rectWidth: width,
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
    const drag = dragRef.current
    if (!drag) {
      const rect = event.currentTarget.getBoundingClientRect()
      const width = rect.width > 0 ? rect.width : stageWidth
      const x = event.clientX - rect.left
      const y = event.clientY - rect.top
      const hoverMode = hitTestMode(x, y, width)
      setCursor(
        hoverMode === 'start' || hoverMode === 'end'
          ? 'ew-resize'
          : hoverMode === 'move'
            ? 'grab'
            : 'crosshair',
      )
      return
    }

    const width = drag.rectWidth
    const x = event.clientX - drag.rectLeft

    if (drag.mode === 'start') {
      const nextStart = clamp(xToTimeAt(x, width), 0, Math.max(0, drag.originEnd - MIN_LOOP_GAP_SEC))
      drag.lastBounds = [nextStart, drag.originEnd]
      scheduleBoundsUpdate(nextStart, drag.originEnd)
    } else if (drag.mode === 'end') {
      const nextEnd = clamp(xToTimeAt(x, width), drag.originStart + MIN_LOOP_GAP_SEC, duration)
      drag.lastBounds = [drag.originStart, nextEnd]
      scheduleBoundsUpdate(drag.originStart, nextEnd)
    } else if (drag.mode === 'move') {
      const movePlotWidth = Math.max(1, width - PAD_X * 2)
      const deltaSec = ((x - drag.originX) / movePlotWidth) * viewDuration
      const span = drag.originEnd - drag.originStart
      const nextStart = clamp(drag.originStart + deltaSec, 0, Math.max(0, duration - span))
      drag.lastBounds = [nextStart, nextStart + span]
      scheduleBoundsUpdate(nextStart, nextStart + span)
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
    cancelPendingBoundsRaf()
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
        if (onCommitBounds) {
          onCommitBounds(selStart, selEnd)
        } else {
          onChangeBounds(selStart, selEnd)
        }
      }
    } else if (finalMode === 'seek' && !disabled) {
      // Plain click outside handles seeks on release so starting a region drag never jumps audio.
      onSeek(originTime)
      drawOverlay()
    } else if (finalMode !== 'seek' && lastBounds) {
      if (onCommitBounds) {
        onCommitBounds(lastBounds[0], lastBounds[1])
      } else {
        onChangeBounds(lastBounds[0], lastBounds[1])
      }
    }
  }

  const cancelDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    cancelPendingBoundsRaf()
    const finalMode = drag.mode
    const lastBounds = drag.lastBounds
    selectBandRef.current = null
    dragRef.current = null
    setCursor('crosshair')
    drawOverlay()

    // Aborted region selections discard the band without altering loop bounds. Handle drags
    // already updated React state during pointerMove, so commit their last bounds to stay in sync.
    if (finalMode !== 'select' && finalMode !== 'seek' && lastBounds) {
      if (onCommitBounds) {
        onCommitBounds(lastBounds[0], lastBounds[1])
      } else {
        onChangeBounds(lastBounds[0], lastBounds[1])
      }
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
      rectWidth: rect.width,
      originX: event.clientX,
      originViewStart: startView,
    }
  }

  const handlePanbarPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = panDragRef.current
    if (!drag || drag.rectWidth <= 0) return

    const deltaRatio = (event.clientX - drag.originX) / drag.rectWidth
    schedulePanUpdate(clamp(drag.originViewStart + deltaRatio * safeDuration, 0, maxViewStart))
  }

  const endPanDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = panDragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    if (panRafRef.current !== null) {
      window.cancelAnimationFrame(panRafRef.current)
      panRafRef.current = null
    }
    flushPendingPan()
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

  return {
    handlePointerDown,
    handlePointerMove,
    handlePointerLeave,
    endDrag,
    cancelDrag,
    handlePanbarPointerDown,
    handlePanbarPointerMove,
    endPanDrag,
    handlePanbarKeyDown,
  }
}
