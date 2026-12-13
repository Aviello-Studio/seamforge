import { useEffect, useRef, useState, type RefObject } from 'react'

const NON_TEXT_INPUT_TYPES = new Set([
  'range',
  'button',
  'checkbox',
  'radio',
  'submit',
  'reset',
  'file',
  'color',
])

const PLAYHEAD_IDLE_POLL_MS = 60
const PLAYHEAD_EPSILON = 0.0005

const FOCUSABLE_SELECTOR = [
  'button:not(:disabled)',
  '[href]',
  'input:not(:disabled)',
  'select:not(:disabled)',
  'textarea:not(:disabled)',
  '[tabindex]:not([tabindex="-1"])',
].join(', ')

export function isTextEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable || target.tagName === 'TEXTAREA') return true
  if (target.tagName === 'INPUT') {
    return !NON_TEXT_INPUT_TYPES.has((target as HTMLInputElement).type.toLowerCase())
  }
  return false
}

export function useElementSize(ref: RefObject<HTMLElement | null>): { width: number; height: number } {
  const [size, setSize] = useState({ width: 0, height: 0 })

  useEffect(() => {
    const el = ref.current
    if (!el) return

    const update = () => {
      const rect = el.getBoundingClientRect()
      const width = Math.max(0, Math.round(rect.width))
      const height = Math.max(0, Math.round(rect.height))
      setSize((prev) => (prev.width === width && prev.height === height ? prev : { width, height }))
    }

    update()
    const observer = new ResizeObserver(update)
    observer.observe(el)
    return () => observer.disconnect()
  }, [ref])

  return size
}

export function usePlayheadSync(
  isPlaying: boolean,
  onSync: () => void,
  playheadRef: RefObject<number>,
  secondaryRef?: RefObject<number>,
): void {
  useEffect(() => {
    let lastPrimary = playheadRef.current
    let lastSecondary = secondaryRef ? secondaryRef.current : 0

    const sync = () => {
      lastPrimary = playheadRef.current
      if (secondaryRef) lastSecondary = secondaryRef.current
      onSync()
    }

    sync()

    if (isPlaying) {
      let frameId = 0
      const tick = () => {
        sync()
        frameId = window.requestAnimationFrame(tick)
      }
      frameId = window.requestAnimationFrame(tick)
      return () => window.cancelAnimationFrame(frameId)
    }

    // Poll refs while paused so external seeks from sibling controls stay synchronized.
    const intervalId = window.setInterval(() => {
      const nextPrimary = playheadRef.current
      const nextSecondary = secondaryRef ? secondaryRef.current : 0
      const primaryMoved =
        Number.isNaN(nextPrimary) !== Number.isNaN(lastPrimary) ||
        Math.abs(nextPrimary - lastPrimary) > PLAYHEAD_EPSILON
      const secondaryMoved =
        secondaryRef !== undefined &&
        (Number.isNaN(nextSecondary) !== Number.isNaN(lastSecondary) ||
          Math.abs(nextSecondary - lastSecondary) > PLAYHEAD_EPSILON)
      if (primaryMoved || secondaryMoved) {
        sync()
      }
    }, PLAYHEAD_IDLE_POLL_MS)

    return () => window.clearInterval(intervalId)
  }, [isPlaying, onSync, playheadRef, secondaryRef])
}

export function getFocusableElements(container: HTMLElement): HTMLElement[] {
  const candidates = Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR))
  return candidates.filter((el) => {
    if (el.tabIndex < 0) return false
    if (el.closest('[inert], [hidden], [aria-hidden="true"]')) return false
    const style = window.getComputedStyle(el)
    return style.display !== 'none' && style.visibility !== 'hidden'
  })
}

export interface ModalFocusTrapOptions {
  initialFocusRef?: RefObject<HTMLElement | null>
  active?: boolean
}

export function useModalFocusTrap(
  containerRef: RefObject<HTMLElement | null>,
  options: ModalFocusTrapOptions = {},
): void {
  const { initialFocusRef, active = true } = options
  const initializedRef = useRef(false)

  // Save prior focus on mount and restore on unmount only, so stacked modals do not fight.
  useEffect(() => {
    const previouslyFocused =
      document.activeElement instanceof HTMLElement ? document.activeElement : null
    return () => {
      if (previouslyFocused && previouslyFocused.isConnected) {
        previouslyFocused.focus()
      }
    }
  }, [])

  useEffect(() => {
    if (!active) return
    const container = containerRef.current
    if (!container) return

    const ensureInitialOrContainedFocus = () => {
      if (!initializedRef.current) {
        initializedRef.current = true
        const preferred = initialFocusRef?.current
        if (preferred && container.contains(preferred)) {
          preferred.focus()
          return
        }
      }
      if (!container.contains(document.activeElement)) {
        const focusables = getFocusableElements(container)
        ;(focusables[0] ?? container).focus()
      }
    }

    ensureInitialOrContainedFocus()

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Tab') return
      const focusables = getFocusableElements(container)
      if (focusables.length === 0) {
        event.preventDefault()
        container.focus()
        return
      }
      const first = focusables[0]
      const last = focusables[focusables.length - 1]
      const activeEl = document.activeElement as HTMLElement | null

      if (event.shiftKey) {
        if (!activeEl || !container.contains(activeEl) || activeEl === first) {
          event.preventDefault()
          last.focus()
        }
      } else if (!activeEl || !container.contains(activeEl) || activeEl === last) {
        event.preventDefault()
        first.focus()
      }
    }

    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [active, containerRef, initialFocusRef])
}

export function isMacPlatform(): boolean {
  if (typeof navigator === 'undefined') return false
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } }
  const platform = nav.userAgentData?.platform || navigator.platform || navigator.userAgent || ''
  return /mac|darwin/i.test(platform)
}

export function formatShortcutTooltip(label: string, isMac: boolean): string {
  if (!isMac) return label
  return label.replace(/\bCtrl\+/g, 'Cmd+')
}
