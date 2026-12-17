import type React from 'react'
import { useEffect, useRef } from 'react'
import { clamp } from './format'

export interface UsePointerScrubOptions {
  enabled: boolean
  padX: number
  scale: number
  onHoverChange: (value: number | null) => void
  onSeek: ((value: number) => void) | undefined
}

/**
 * Shared pointer-capture scrubbing helper for waveform decks and mix curve scopes.
 * Guards against stuck drags on `lostpointercapture`, focus switches, and `enabled` transitions.
 */
export function usePointerScrub({
  enabled,
  padX,
  scale,
  onHoverChange,
  onSeek,
}: UsePointerScrubOptions) {
  const dragPointerIdRef = useRef<number | null>(null)
  const onHoverRef = useRef(onHoverChange)
  onHoverRef.current = onHoverChange

  useEffect(() => {
    if (!enabled) {
      dragPointerIdRef.current = null
      onHoverRef.current(null)
    }
  }, [enabled])

  const pointerToValue = (event: React.PointerEvent<HTMLDivElement>): number => {
    const rect = event.currentTarget.getBoundingClientRect()
    const plotW = Math.max(1, rect.width - padX * 2)
    return clamp((event.clientX - rect.left - padX) / plotW, 0, 1) * scale
  }

  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!enabled || event.button !== 0) return
    event.preventDefault()
    event.currentTarget.setPointerCapture(event.pointerId)
    dragPointerIdRef.current = event.pointerId
    const val = pointerToValue(event)
    onHoverRef.current(val)
    onSeek?.(val)
  }

  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!enabled) return
    const val = pointerToValue(event)
    onHoverRef.current(val)
    if (dragPointerIdRef.current === event.pointerId) {
      if (event.pointerType === 'mouse' && (event.buttons & 1) === 0) {
        dragPointerIdRef.current = null
        return
      }
      onSeek?.(val)
    }
  }

  const onPointerUp = (event: React.PointerEvent<HTMLDivElement>) => {
    if (dragPointerIdRef.current !== event.pointerId) return
    dragPointerIdRef.current = null
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
  }

  const onLostPointerCapture = () => {
    dragPointerIdRef.current = null
  }

  const onPointerLeave = () => {
    onHoverRef.current(null)
  }

  return {
    onPointerDown,
    onPointerMove,
    onPointerUp,
    onPointerCancel: onPointerUp,
    onLostPointerCapture,
    onPointerLeave,
  }
}
