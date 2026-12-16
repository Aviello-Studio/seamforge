import type React from 'react'
import { useEffect, useRef } from 'react'
import { clamp } from './format'

const HANDLE_HIT_PX = 12

type TrimDragMode = 'start' | 'end' | 'seek' | null

interface TrimDragState {
  mode: TrimDragMode
  pointerId: number
  rectLeft: number
  rectWidth: number
}

export interface UseTrimDragParams {
  trimStart: number
  trimEnd: number
  stageWidth: number
  stageRef: React.RefObject<HTMLDivElement | null>
  timeToX: (timeSec: number, widthOverride?: number) => number
  xToTime: (px: number, widthOverride?: number) => number
  onUpdateTrimStart: (rawStart: number) => void
  onUpdateTrimEnd: (rawEnd: number) => void
  onSeekPreview: (positionSec: number) => void
}

export function useTrimDrag({
  trimStart,
  trimEnd,
  stageWidth,
  stageRef,
  timeToX,
  xToTime,
  onUpdateTrimStart,
  onUpdateTrimEnd,
  onSeekPreview,
}: UseTrimDragParams) {
  const cursorRef = useRef<string>('crosshair')
  const dragRef = useRef<TrimDragState | null>(null)

  const setCursor = (next: string) => {
    if (cursorRef.current === next && stageRef.current?.style.cursor === next) return
    cursorRef.current = next
    if (stageRef.current) {
      stageRef.current.style.cursor = next
    }
  }

  useEffect(() => {
    const stage = stageRef.current
    if (stage) {
      stage.style.cursor = cursorRef.current
    }
    return () => {
      if (stage) {
        stage.style.cursor = ''
      }
      cursorRef.current = 'crosshair'
      dragRef.current = null
    }
  }, [stageRef])

  const handlePointerLeave = () => {
    if (!dragRef.current) {
      setCursor('crosshair')
    }
  }

  const hitTestHandle = (x: number, width: number): TrimDragMode => {
    const distStart = Math.abs(x - timeToX(trimStart, width))
    const distEnd = Math.abs(x - timeToX(trimEnd, width))

    if (distStart <= HANDLE_HIT_PX && distEnd <= HANDLE_HIT_PX) {
      return distStart <= distEnd ? 'start' : 'end'
    }
    if (distStart <= HANDLE_HIT_PX) return 'start'
    if (distEnd <= HANDLE_HIT_PX) return 'end'
    return 'seek'
  }

  const handlePointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    const rect = event.currentTarget.getBoundingClientRect()
    const width = rect.width > 0 ? rect.width : stageWidth
    if (width <= 0) return
    const x = event.clientX - rect.left
    const mode = hitTestHandle(x, width)

    event.currentTarget.setPointerCapture(event.pointerId)
    dragRef.current = { mode, pointerId: event.pointerId, rectLeft: rect.left, rectWidth: width }

    if (mode === 'start' || mode === 'end') {
      setCursor('ew-resize')
    } else if (mode === 'seek') {
      const target = clamp(xToTime(x, width), trimStart, trimEnd)
      onSeekPreview(target)
    }
  }

  const handlePointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag) {
      const rect = event.currentTarget.getBoundingClientRect()
      const width = rect.width > 0 ? rect.width : stageWidth
      if (width <= 0) return
      const hover = hitTestHandle(event.clientX - rect.left, width)
      setCursor(hover === 'start' || hover === 'end' ? 'ew-resize' : 'crosshair')
      return
    }

    const width = drag.rectWidth
    const x = event.clientX - drag.rectLeft
    if (drag.mode === 'start') {
      onUpdateTrimStart(xToTime(x, width))
    } else if (drag.mode === 'end') {
      onUpdateTrimEnd(xToTime(x, width))
    } else if (drag.mode === 'seek') {
      const target = clamp(xToTime(x, width), trimStart, trimEnd)
      onSeekPreview(target)
    }
  }

  const endDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    if (drag.mode === 'seek' && drag.rectWidth > 0) {
      const target = clamp(
        xToTime(event.clientX - drag.rectLeft, drag.rectWidth),
        trimStart,
        trimEnd,
      )
      onSeekPreview(target)
    }
    dragRef.current = null
    setCursor('crosshair')
  }

  const cancelDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    dragRef.current = null
    setCursor('crosshair')
  }

  return {
    handlePointerDown,
    handlePointerMove,
    handlePointerLeave,
    endDrag,
    cancelDrag,
  }
}
