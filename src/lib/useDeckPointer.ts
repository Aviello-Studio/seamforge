import type React from 'react'
import { useEffect, useRef } from 'react'
import { clamp } from './format'
import { clampCueSec, snapTimeToBeats } from './transitionCues'

const DECK_MARKER_HIT_PX = 10

type DragMode = 'none' | 'seek' | 'marker'

export interface UseDeckPointerOptions {
  duration: number
  padX: number
  canSeek: boolean
  canDragMarker: boolean
  markerSec: number | null
  beatTimes?: readonly number[]
  onHoverSeekChange: (sec: number | null) => void
  onHoverMarkerChange: (hovering: boolean) => void
  onDraggingMarkerChange: (dragging: boolean) => void
  onSeek: ((sec: number) => void) | undefined
  onDragMarker: ((sec: number) => void) | undefined
  onCommitMarker: ((sec: number) => void) | undefined
}

export function useDeckPointer({
  duration,
  padX,
  canSeek,
  canDragMarker,
  markerSec,
  beatTimes = [],
  onHoverSeekChange,
  onHoverMarkerChange,
  onDraggingMarkerChange,
  onSeek,
  onDragMarker,
  onCommitMarker,
}: UseDeckPointerOptions) {
  const dragModeRef = useRef<DragMode>('none')
  const pointerIdRef = useRef<number | null>(null)
  const dragOffsetPxRef = useRef(0)
  const startMarkerSecRef = useRef(0)
  const latestMarkerSecRef = useRef(0)
  const movedMarkerRef = useRef(false)

  const callbacksRef = useRef({
    onHoverSeekChange,
    onHoverMarkerChange,
    onDraggingMarkerChange,
    onSeek,
    onDragMarker,
    onCommitMarker,
  })
  useEffect(() => {
    callbacksRef.current = {
      onHoverSeekChange,
      onHoverMarkerChange,
      onDraggingMarkerChange,
      onSeek,
      onDragMarker,
      onCommitMarker,
    }
  }, [
    onCommitMarker,
    onDragMarker,
    onDraggingMarkerChange,
    onHoverMarkerChange,
    onHoverSeekChange,
    onSeek,
  ])

  useEffect(() => {
    if (!canSeek && dragModeRef.current === 'seek') {
      dragModeRef.current = 'none'
      pointerIdRef.current = null
      callbacksRef.current.onHoverSeekChange(null)
    }
  }, [canSeek])

  useEffect(() => {
    if (!canDragMarker && dragModeRef.current === 'marker') {
      dragModeRef.current = 'none'
      pointerIdRef.current = null
      callbacksRef.current.onDraggingMarkerChange(false)
      callbacksRef.current.onHoverMarkerChange(false)
    }
  }, [canDragMarker])

  const getPlotMetrics = (el: HTMLDivElement) => {
    const rect = el.getBoundingClientRect()
    const plotW = Math.max(1, rect.width - padX * 2)
    return { rect, plotW }
  }

  const localXToSec = (localX: number, plotW: number): number =>
    clamp((localX - padX) / plotW, 0, 1) * duration

  const isNearMarker = (localX: number, plotW: number): boolean => {
    if (!canDragMarker || markerSec === null || duration <= 0) return false
    const markerX = padX + clamp(markerSec / duration, 0, 1) * plotW
    return Math.abs(localX - markerX) <= DECK_MARKER_HIT_PX
  }

  const computeMarkerSec = (localX: number, plotW: number, freeMove: boolean): number => {
    const raw = localXToSec(localX - dragOffsetPxRef.current, plotW)
    const snapped = freeMove || beatTimes.length === 0 ? raw : snapTimeToBeats(raw, beatTimes)
    return clampCueSec(snapped, duration)
  }

  const finishMarkerDrag = (commit: boolean) => {
    if (dragModeRef.current !== 'marker') return
    dragModeRef.current = 'none'
    pointerIdRef.current = null
    callbacksRef.current.onDraggingMarkerChange(false)
    const finalSec = latestMarkerSecRef.current
    const changed = movedMarkerRef.current && Math.abs(finalSec - startMarkerSecRef.current) > 1e-4
    movedMarkerRef.current = false
    if (commit && changed) {
      callbacksRef.current.onCommitMarker?.(finalSec)
    }
  }

  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || duration <= 0) return
    const { rect, plotW } = getPlotMetrics(event.currentTarget)
    const localX = event.clientX - rect.left

    if (canDragMarker && markerSec !== null && isNearMarker(localX, plotW)) {
      event.preventDefault()
      event.currentTarget.setPointerCapture(event.pointerId)
      const markerX = padX + clamp(markerSec / duration, 0, 1) * plotW
      dragModeRef.current = 'marker'
      pointerIdRef.current = event.pointerId
      dragOffsetPxRef.current = localX - markerX
      startMarkerSecRef.current = markerSec
      latestMarkerSecRef.current = markerSec
      movedMarkerRef.current = false
      callbacksRef.current.onHoverSeekChange(null)
      callbacksRef.current.onHoverMarkerChange(true)
      callbacksRef.current.onDraggingMarkerChange(true)
      return
    }

    if (!canSeek) return
    event.preventDefault()
    event.currentTarget.setPointerCapture(event.pointerId)
    dragModeRef.current = 'seek'
    pointerIdRef.current = event.pointerId
    const sec = localXToSec(localX, plotW)
    callbacksRef.current.onHoverSeekChange(sec)
    callbacksRef.current.onSeek?.(sec)
  }

  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (duration <= 0) return
    const { rect, plotW } = getPlotMetrics(event.currentTarget)
    const localX = event.clientX - rect.left

    if (dragModeRef.current === 'marker' && pointerIdRef.current === event.pointerId) {
      if (event.pointerType === 'mouse' && (event.buttons & 1) === 0) {
        finishMarkerDrag(true)
        return
      }
      const nextSec = computeMarkerSec(localX, plotW, event.shiftKey)
      movedMarkerRef.current = true
      latestMarkerSecRef.current = nextSec
      callbacksRef.current.onDragMarker?.(nextSec)
      return
    }

    if (dragModeRef.current === 'seek' && pointerIdRef.current === event.pointerId) {
      if (event.pointerType === 'mouse' && (event.buttons & 1) === 0) {
        dragModeRef.current = 'none'
        pointerIdRef.current = null
        return
      }
      const sec = localXToSec(localX, plotW)
      callbacksRef.current.onHoverSeekChange(sec)
      callbacksRef.current.onSeek?.(sec)
      return
    }

    const near = isNearMarker(localX, plotW)
    callbacksRef.current.onHoverMarkerChange(near)
    if (near) {
      callbacksRef.current.onHoverSeekChange(null)
    } else if (canSeek) {
      callbacksRef.current.onHoverSeekChange(localXToSec(localX, plotW))
    } else {
      callbacksRef.current.onHoverSeekChange(null)
    }
  }

  const onPointerUp = (event: React.PointerEvent<HTMLDivElement>) => {
    if (pointerIdRef.current !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    if (dragModeRef.current === 'marker') {
      finishMarkerDrag(true)
    } else {
      dragModeRef.current = 'none'
      pointerIdRef.current = null
    }
  }

  const onPointerCancel = (event: React.PointerEvent<HTMLDivElement>) => {
    if (pointerIdRef.current !== event.pointerId) return
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    if (dragModeRef.current === 'marker') {
      finishMarkerDrag(true)
    } else {
      dragModeRef.current = 'none'
      pointerIdRef.current = null
    }
  }

  const onLostPointerCapture = () => {
    if (dragModeRef.current === 'marker') {
      finishMarkerDrag(true)
    } else {
      dragModeRef.current = 'none'
      pointerIdRef.current = null
    }
  }

  const onPointerLeave = () => {
    if (dragModeRef.current === 'none') {
      callbacksRef.current.onHoverMarkerChange(false)
      callbacksRef.current.onHoverSeekChange(null)
    }
  }

  return {
    onPointerDown,
    onPointerMove,
    onPointerUp,
    onPointerCancel,
    onLostPointerCapture,
    onPointerLeave,
  }
}
