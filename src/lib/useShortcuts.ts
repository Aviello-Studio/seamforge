import { useEffect, useRef } from 'react'
import type { LoopCandidate } from '../api/types'
import { isTextEditableTarget } from './dom'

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
  openHelp: () => void
}

// Global capture-phase keyboard handling. Deps are read through a ref so the listener binds
// once and never closes over stale state; callers pass fresh wrappers on every render.
export function useShortcuts(deps: ShortcutDeps): void {
  const depsRef = useRef(deps)
  depsRef.current = deps

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const d = depsRef.current
      if (d.blocked) return
      const target = event.target as HTMLElement | null

      if ((event.ctrlKey || event.metaKey) && event.code === 'KeyO') {
        event.preventDefault()
        d.openFile()
        return
      }
      if ((event.ctrlKey || event.metaKey) && event.code === 'KeyS') {
        if (!d.hasAudio) return
        event.preventDefault()
        d.exportLoop()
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
        d.openHelp()
        return
      }

      if (!d.hasAudio) return

      if (event.code === 'Space' && !event.ctrlKey && !event.metaKey && !event.altKey) {
        event.preventDefault()
        event.stopPropagation()
        if (!event.repeat) {
          d.togglePlay()
        }
        return
      }

      if (target?.tagName === 'SELECT') return

      if (event.code === 'KeyS' && !event.ctrlKey && !event.metaKey && !event.repeat) {
        event.preventDefault()
        d.auditionSeam()
      } else if (event.code === 'KeyM' && !event.ctrlKey && !event.metaKey && !event.repeat) {
        event.preventDefault()
        d.toggleMute()
      } else if (/^Digit[1-8]$/.test(event.code) && !event.ctrlKey && !event.metaKey) {
        const candidate = d.candidates[Number(event.code.slice(5)) - 1]
        if (candidate) {
          event.preventDefault()
          d.selectCandidate(candidate)
        }
      }
    }
    // Capture phase intercepts Space before a focused button consumes it.
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [])
}