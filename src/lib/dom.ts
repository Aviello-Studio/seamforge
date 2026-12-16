import { useCallback, useEffect, useRef, useState, type RefObject } from 'react'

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

const FOCUSABLE_SELECTOR = [
  'button:not(:disabled)',
  '[href]',
  'input:not(:disabled)',
  'select:not(:disabled)',
  'textarea:not(:disabled)',
  '[tabindex]:not([tabindex="-1"])',
].join(', ')

const ALWAYS_INTERACTIVE_SPACE_SELECTOR = [
  'select',
  'a[href]',
  'summary',
  'input[type="checkbox"]',
  'input[type="radio"]',
  '[role="radio"]',
  '[role="menuitem"]',
  '[role="option"]',
  '[role="checkbox"]',
  '[role="switch"]',
].join(', ')

const BUTTON_SPACE_SELECTOR = [
  'button',
  'input[type="button"]',
  'input[type="submit"]',
  'input[type="reset"]',
].join(', ')

export type InteractionModality = 'keyboard' | 'pointer'

let interactionModality: InteractionModality = 'keyboard'
let modalityListenersInstalled = false

export function ensureModalityListeners(): void {
  if (modalityListenersInstalled || typeof window === 'undefined') return
  modalityListenersInstalled = true
  window.addEventListener(
    'pointerdown',
    () => {
      interactionModality = 'pointer'
    },
    { capture: true, passive: true },
  )
  window.addEventListener(
    'keydown',
    (event: KeyboardEvent) => {
      // Only Tab moves focus onto native buttons; Arrow keys pan/scrub without moving focus to buttons.
      if (event.key === 'Tab') {
        interactionModality = 'keyboard'
      }
    },
    { capture: true, passive: true },
  )
}

export function getInteractionModality(): InteractionModality {
  ensureModalityListeners()
  return interactionModality
}

export function resetInteractionModalityForTests(modality: InteractionModality = 'keyboard'): void {
  ensureModalityListeners()
  interactionModality = modality
}

export function isTextEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable || target.tagName === 'TEXTAREA') return true
  if (target instanceof HTMLInputElement) {
    return !NON_TEXT_INPUT_TYPES.has(target.type.toLowerCase())
  }
  return false
}

export function isInteractiveSpaceTarget(target: EventTarget | null): boolean {
  ensureModalityListeners()
  const element =
    target instanceof Element ? target : target instanceof Node ? target.parentElement : null
  if (!element) return false
  if (element.closest(ALWAYS_INTERACTIVE_SPACE_SELECTOR) !== null) return true
  if (element.closest(BUTTON_SPACE_SELECTOR) !== null) {
    return interactionModality === 'keyboard'
  }
  return false
}

export function blurPointerFocusedButton(target: EventTarget | null): void {
  if (interactionModality !== 'pointer') return
  if (target instanceof HTMLElement && target.closest(BUTTON_SPACE_SELECTOR) !== null) {
    target.blur()
  }
}

export interface ElementSize {
  width: number
  height: number
  dpr: number
}

function readClampedDpr(): number {
  if (typeof window === 'undefined') return 1
  return Math.min(window.devicePixelRatio || 1, 2)
}

export function useElementSize(ref: RefObject<HTMLElement | null>): ElementSize {
  const [size, setSize] = useState<ElementSize>(() => ({
    width: 0,
    height: 0,
    dpr: readClampedDpr(),
  }))

  useEffect(() => {
    const el = ref.current
    if (!el) return

    const applySize = (rawWidth: number, rawHeight: number) => {
      const width = Math.max(0, Math.round(rawWidth))
      const height = Math.max(0, Math.round(rawHeight))
      const dpr = readClampedDpr()
      setSize((prev) =>
        prev.width === width && prev.height === height && prev.dpr === dpr
          ? prev
          : { width, height, dpr },
      )
    }

    const initialRect = el.getBoundingClientRect()
    applySize(initialRect.width, initialRect.height)

    const observer = new ResizeObserver((entries) => {
      const entry = entries[entries.length - 1]
      if (entry) {
        applySize(entry.contentRect.width, entry.contentRect.height)
      }
    })
    observer.observe(el)

    let active = true
    let cleanupDpr: (() => void) | null = null
    const observeDpr = () => {
      if (!active || typeof window.matchMedia !== 'function') return
      const currentDpr = window.devicePixelRatio || 1
      const mql = window.matchMedia(`(resolution: ${currentDpr}dppx)`)
      if (typeof mql.addEventListener !== 'function') return
      const onChange = () => {
        mql.removeEventListener('change', onChange)
        cleanupDpr = null
        const nextDpr = readClampedDpr()
        setSize((prev) => (prev.dpr === nextDpr ? prev : { ...prev, dpr: nextDpr }))
        observeDpr()
      }
      mql.addEventListener('change', onChange)
      cleanupDpr = () => mql.removeEventListener('change', onChange)
    }
    observeDpr()

    return () => {
      active = false
      observer.disconnect()
      cleanupDpr?.()
    }
  }, [ref])

  return size
}

export function useRafCoalesced(callback: () => void): () => void {
  const callbackRef = useRef(callback)
  callbackRef.current = callback
  const rafIdRef = useRef<number | null>(null)

  const cancel = useCallback(() => {
    if (rafIdRef.current !== null) {
      window.cancelAnimationFrame(rafIdRef.current)
      rafIdRef.current = null
    }
  }, [])

  useEffect(() => cancel, [cancel])

  return useCallback(() => {
    if (rafIdRef.current !== null) return
    if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') {
      callbackRef.current()
      return
    }
    rafIdRef.current = window.requestAnimationFrame(() => {
      rafIdRef.current = null
      callbackRef.current()
    })
  }, [])
}

function getFocusableElements(container: HTMLElement): HTMLElement[] {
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
  restoreFocus?: boolean
}

export function useModalFocusTrap(
  containerRef: RefObject<HTMLElement | null>,
  options: ModalFocusTrapOptions = {},
): void {
  const { initialFocusRef, active = true, restoreFocus = true } = options
  const initializedRef = useRef(false)
  const restoreFocusRef = useRef(restoreFocus)
  restoreFocusRef.current = restoreFocus

  // Save prior focus on mount and restore on unmount only when navigated by keyboard,
  // so mouse clicks on toolbar buttons (like Open) never trap subsequent Space playback.
  useEffect(() => {
    ensureModalityListeners()
    const previouslyFocused =
      document.activeElement instanceof HTMLElement ? document.activeElement : null
    return () => {
      if (
        restoreFocusRef.current &&
        previouslyFocused &&
        previouslyFocused.isConnected &&
        interactionModality === 'keyboard'
      ) {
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
        const preferred = initialFocusRef?.current
        if (preferred && container.contains(preferred)) {
          preferred.focus()
        } else {
          const focusables = getFocusableElements(container)
          ;(focusables[0] ?? container).focus()
        }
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
      const activeEl =
        document.activeElement instanceof HTMLElement ? document.activeElement : null

      if (event.shiftKey) {
        if (
          !activeEl ||
          !container.contains(activeEl) ||
          activeEl === container ||
          activeEl === first
        ) {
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
  const platform = nav.userAgentData?.platform || navigator.userAgent || ''
  return /mac|darwin/i.test(platform)
}

export function formatShortcutTooltip(label: string, isMac: boolean): string {
  if (!isMac) return label
  return label.replace(/\bCtrl\+/g, 'Cmd+')
}
