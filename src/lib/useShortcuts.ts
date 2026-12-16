import { useEffect, useEffectEvent } from 'react'
import type { LoopCandidate } from '../api/types'
import {
  blurPointerFocusedButton,
  ensureModalityListeners,
  isInteractiveSpaceTarget,
  isTextEditableTarget,
} from './dom'

export interface ShortcutDeps {
  /** True while a modal/dialog owns the keyboard (trim, confirm, shortcuts). */
  blocked: boolean
  hasAudio: boolean
  candidates: LoopCandidate[]
  openFile: () => void
  exportLoop: () => void
  togglePlay: () => void
  auditionSeam: () => void
  toggleMute: () => void
  selectCandidate: (candidate: LoopCandidate) => void
  selectCandidateByIndex?: (index: number) => boolean
  openHelp: () => void
}

// Global capture-phase keyboard handling.
export function useShortcuts(deps: ShortcutDeps): void {
  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (deps.blocked) return
    const target = event.target instanceof HTMLElement ? event.target : null

    if ((event.ctrlKey || event.metaKey) && !event.altKey && event.code === 'KeyO') {
      event.preventDefault()
      deps.openFile()
      return
    }
    if ((event.ctrlKey || event.metaKey) && !event.altKey && event.code === 'KeyS') {
      if (!deps.hasAudio) return
      event.preventDefault()
      deps.exportLoop()
      return
    }
    if (isTextEditableTarget(target)) return

    if (
      event.key === '?' &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.repeat &&
      target?.tagName !== 'SELECT'
    ) {
      event.preventDefault()
      deps.openHelp()
      return
    }

    if (!deps.hasAudio) return

    if (event.code === 'Space' && !event.ctrlKey && !event.metaKey && !event.altKey) {
      if (isInteractiveSpaceTarget(event.target)) return
      blurPointerFocusedButton(event.target)
      event.preventDefault()
      event.stopPropagation()
      if (!event.repeat) {
        deps.togglePlay()
      }
      return
    }

    if (target?.tagName === 'SELECT') return

    const plainKey = !event.ctrlKey && !event.metaKey && !event.altKey && !event.repeat
    if (plainKey && event.code === 'KeyS') {
      event.preventDefault()
      deps.auditionSeam()
    } else if (plainKey && event.code === 'KeyM') {
      event.preventDefault()
      deps.toggleMute()
    } else if (plainKey && /^Digit[1-8]$/.test(event.code)) {
      const idx = Number(event.code.slice(5)) - 1
      if (deps.selectCandidateByIndex) {
        if (deps.selectCandidateByIndex(idx)) {
          event.preventDefault()
        }
      } else {
        const candidate = deps.candidates[idx]
        if (candidate) {
          event.preventDefault()
          deps.selectCandidate(candidate)
        }
      }
    }
  })

  useEffect(() => {
    ensureModalityListeners()
    // Capture phase intercepts Space on non-interactive targets before default page scrolling.
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [])
}
