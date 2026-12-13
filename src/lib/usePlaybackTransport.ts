import { useCallback, useEffect, useRef, useState, type MutableRefObject } from 'react'
import {
  auditionSeam,
  getPlaybackState,
  isTauriRuntime,
  parseBackendError,
  pausePlayback,
  playLoop,
  playTrimPreview,
  seekPlayback,
  setPlaybackVolume,
} from '../api/backend'
import type { CrossfadeCurve, PlaybackMode, PlaybackState } from '../api/types'
import { DEFAULT_AUDITION_LEAD_SEC } from './analysis'
import { clamp } from './format'
import { createRequestSeq } from './requestSeq'

const VOLUME_STORAGE_KEY = 'seamforge.volume'
const MUTED_STORAGE_KEY = 'seamforge.muted'

function readSavedVolume(): number {
  try {
    const saved = window.localStorage.getItem(VOLUME_STORAGE_KEY)
    const parsed = saved === null ? Number.NaN : Number(saved)
    return Number.isFinite(parsed) ? clamp(parsed, 0, 1) : 0.85
  } catch {
    // localStorage may be unavailable in restricted webview contexts.
    return 0.85
  }
}

function readSavedMuted(): boolean {
  try {
    return window.localStorage.getItem(MUTED_STORAGE_KEY) === '1'
  } catch {
    // localStorage may be unavailable in restricted webview contexts.
    return false
  }
}

// Matches Rust playback::engine::MAX_AUDITION_DURATION_FRAC (0.45).
const MAX_AUDITION_DURATION_FRAC = 0.45

export function defaultAuditionPoint(loopStart: number, loopEnd: number): number {
  return Math.max(
    loopStart,
    loopEnd - Math.min(DEFAULT_AUDITION_LEAD_SEC, (loopEnd - loopStart) * MAX_AUDITION_DURATION_FRAC),
  )
}

export interface PlaybackTransportOptions {
  start: number
  end: number
  curve: CrossfadeCurve
  effectiveCrossfadeMs: number
  loopDuration: number
  hasAudio: boolean
  isSeamRenderPending: () => boolean
  syncSeamNow: (
    start: number,
    end: number,
    fadeMs: number,
    curve: CrossfadeCurve,
  ) => Promise<boolean>
  /** Composes the localized status text for playback errors. */
  reportPlaybackError: (message: string) => void
  /** Composes the localized transient status for seam-audition errors. */
  reportAuditionError: (message: string) => void
  /** Composes the localized persistent status for trim-preview errors. */
  reportTrimPreviewError: (message: string) => void
  /** Clears the persistent status after a successful audition. */
  onAuditionSuccess: () => void
}

export interface PlaybackTransport {
  isPlaying: boolean
  playbackMode: PlaybackMode
  audioAvailable: boolean
  audioError: string | null
  volume: number
  muted: boolean
  playheadRef: MutableRefObject<number>
  loopOffsetRef: MutableRefObject<number>
  applyPlaybackState: (state: PlaybackState) => void
  /** Invalidates in-flight poll results; call before mutating playback state externally. */
  bumpSeekSeq: () => void
  /** Best-effort teardown used before loading, clearing, or confirming a trim. */
  resetTransport: () => void
  handleChangeVolume: (nextVolume: number) => void
  handleToggleMute: () => void
  handleTogglePlay: () => Promise<void>
  handleAuditionSeam: () => Promise<void>
  handleSeek: (timeSec: number) => Promise<void>
  handleTrimSeekPreview: (positionSec: number) => void
  handleTrimPlayPreview: (trimStart: number, trimEnd: number, fromSec?: number) => Promise<void>
  handleTrimPausePreview: () => Promise<void>
}

// Owns playback state, playhead refs, the backend state poll, volume persistence, and the
// trim-preview seek plumbing. Session-dependent values arrive through `options` and are read
// via a ref so handlers never close over stale bounds.
export function usePlaybackTransport(options: PlaybackTransportOptions): PlaybackTransport {
  const [isPlaying, setIsPlaying] = useState(false)
  const [playbackMode, setPlaybackMode] = useState<PlaybackMode>('idle')
  const [audioAvailable, setAudioAvailable] = useState(true)
  const [audioError, setAudioError] = useState<string | null>(null)
  const [volume, setVolume] = useState<number>(readSavedVolume)
  const [muted, setMuted] = useState<boolean>(readSavedMuted)

  const playheadRef = useRef(0)
  const loopOffsetRef = useRef(0)
  const seekSeq = useRef(createRequestSeq()).current
  const pendingTrimSeekRef = useRef<number | null>(null)
  const trimSeekInFlightRef = useRef(false)

  const optionsRef = useRef(options)
  optionsRef.current = options

  const applyPlaybackState = useCallback((state: PlaybackState) => {
    seekSeq.invalidate()
    setIsPlaying(state.playing)
    setPlaybackMode(state.mode)
    setAudioAvailable(state.audioAvailable)
    setAudioError(state.audioError ?? null)
    playheadRef.current = state.positionSec
    loopOffsetRef.current = state.loopOffsetSec
  }, [])

  const bumpSeekSeq = useCallback(() => {
    seekSeq.invalidate()
  }, [])

  const resetTransport = useCallback(() => {
    pendingTrimSeekRef.current = null
    seekSeq.invalidate()
    setIsPlaying(false)
    setPlaybackMode('idle')
  }, [])

  const handleChangeVolume = (nextVolume: number) => {
    const clamped = clamp(nextVolume, 0, 1)
    setVolume(clamped)
    if (clamped > 0) setMuted(false)
  }

  const handleToggleMute = useCallback(() => {
    setMuted((prev) => {
      if (prev && volume <= 0.001) setVolume(0.5)
      return !prev
    })
  }, [volume])

  // Volume sync runs on mount and slider ticks; ignore backend errors when audio is unavailable.
  useEffect(() => {
    void setPlaybackVolume(muted ? 0 : volume).catch(() => undefined)
    try {
      window.localStorage.setItem(VOLUME_STORAGE_KEY, volume.toFixed(2))
    } catch {
      // Ignore storage quota or restricted-context failures.
    }
  }, [muted, volume])

  useEffect(() => {
    try {
      window.localStorage.setItem(MUTED_STORAGE_KEY, muted ? '1' : '0')
    } catch {
      // Ignore storage quota or restricted-context failures.
    }
  }, [muted])

  // Poll playhead into refs so playback does not re-render the app on every tick.
  useEffect(() => {
    if (!isPlaying || !isTauriRuntime()) return
    let stopped = false
    let timerId = 0

    const poll = async () => {
      if (stopped) return
      const seqBefore = seekSeq.peek()
      try {
        const state = await getPlaybackState()
        if (stopped) return
        setAudioAvailable(state.audioAvailable)
        setAudioError(state.audioError ?? null)
        // Skip applying stale positions when a user seek or state change occurred mid-poll.
        if (seekSeq.isCurrent(seqBefore)) {
          playheadRef.current = state.positionSec
          loopOffsetRef.current = state.loopOffsetSec
          if (!state.playing) {
            setIsPlaying(false)
            setPlaybackMode(state.mode)
            return
          }
        }
      } catch {
        // Transient IPC poll failures self-heal on the next tick.
      }
      if (!stopped) {
        timerId = window.setTimeout(() => void poll(), 24)
      }
    }

    void poll()
    return () => {
      stopped = true
      window.clearTimeout(timerId)
    }
  }, [isPlaying])

  const handleTogglePlay = useCallback(async () => {
    const opts = optionsRef.current
    if (!opts.hasAudio) return
    try {
      if (isPlaying && playbackMode === 'loop') {
        applyPlaybackState(await pausePlayback())
      } else {
        // Preview-only boundary syncs leave the committed render stale; finish it before playing.
        if (opts.isSeamRenderPending()) {
          const synced = await opts.syncSeamNow(
            opts.start,
            opts.end,
            opts.effectiveCrossfadeMs,
            opts.curve,
          )
          if (!synced) return
        }
        const from =
          playheadRef.current >= opts.start && playheadRef.current < opts.end
            ? playheadRef.current
            : defaultAuditionPoint(opts.start, opts.end)
        applyPlaybackState(await playLoop(from))
      }
    } catch (error) {
      opts.reportPlaybackError(parseBackendError(error).message)
    }
  }, [applyPlaybackState, isPlaying, playbackMode])

  const handleAuditionSeam = useCallback(async () => {
    const opts = optionsRef.current
    if (!opts.hasAudio) return
    try {
      // Preview-only boundary syncs leave the committed render stale; finish it before auditioning.
      if (opts.isSeamRenderPending()) {
        const synced = await opts.syncSeamNow(
          opts.start,
          opts.end,
          opts.effectiveCrossfadeMs,
          opts.curve,
        )
        if (!synced) return
      }
      applyPlaybackState(await auditionSeam(DEFAULT_AUDITION_LEAD_SEC))
      opts.onAuditionSuccess()
    } catch (error) {
      opts.reportAuditionError(parseBackendError(error).message)
    }
  }, [applyPlaybackState])

  const handleSeek = useCallback(
    async (timeSec: number) => {
      const opts = optionsRef.current
      if (!opts.hasAudio) return
      const clamped = clamp(timeSec, opts.start, opts.end)
      const seq = seekSeq.next()
      playheadRef.current = clamped
      loopOffsetRef.current = clamp(clamped - opts.start, 0, Math.max(0, opts.loopDuration))
      if (isPlaying && playbackMode === 'loop') {
        try {
          const state = await seekPlayback(clamped)
          if (seekSeq.isCurrent(seq)) {
            playheadRef.current = state.positionSec
            loopOffsetRef.current = state.loopOffsetSec
          }
        } catch (error) {
          opts.reportPlaybackError(parseBackendError(error).message)
        }
      }
    },
    [isPlaying, playbackMode],
  )

  const flushPendingTrimSeek = useCallback(async () => {
    if (trimSeekInFlightRef.current) return
    trimSeekInFlightRef.current = true
    try {
      while (pendingTrimSeekRef.current !== null) {
        const target = pendingTrimSeekRef.current
        pendingTrimSeekRef.current = null
        const seq = seekSeq.peek()
        const state = await seekPlayback(target)
        if (pendingTrimSeekRef.current === null && seekSeq.isCurrent(seq)) {
          playheadRef.current = state.positionSec
          loopOffsetRef.current = state.loopOffsetSec
        }
      }
    } catch (error) {
      optionsRef.current.reportPlaybackError(parseBackendError(error).message)
    } finally {
      trimSeekInFlightRef.current = false
    }
  }, [])

  const handleTrimSeekPreview = useCallback(
    (positionSec: number) => {
      seekSeq.invalidate()
      playheadRef.current = positionSec
      if (isPlaying && playbackMode === 'trim') {
        pendingTrimSeekRef.current = positionSec
        void flushPendingTrimSeek()
      }
    },
    [flushPendingTrimSeek, isPlaying, playbackMode],
  )

  const handleTrimPlayPreview = useCallback(
    async (trimStart: number, trimEnd: number, fromSec?: number) => {
      try {
        pendingTrimSeekRef.current = null
        applyPlaybackState(await playTrimPreview(trimStart, trimEnd, fromSec ?? trimStart))
      } catch (error) {
        optionsRef.current.reportTrimPreviewError(parseBackendError(error).message)
      }
    },
    [applyPlaybackState],
  )

  const handleTrimPausePreview = useCallback(async () => {
    try {
      pendingTrimSeekRef.current = null
      applyPlaybackState(await pausePlayback())
    } catch (error) {
      seekSeq.invalidate()
      setIsPlaying(false)
      optionsRef.current.reportPlaybackError(parseBackendError(error).message)
    }
  }, [applyPlaybackState])

  return {
    isPlaying,
    playbackMode,
    audioAvailable,
    audioError,
    volume,
    muted,
    playheadRef,
    loopOffsetRef,
    applyPlaybackState,
    bumpSeekSeq,
    resetTransport,
    handleChangeVolume,
    handleToggleMute,
    handleTogglePlay,
    handleAuditionSeam,
    handleSeek,
    handleTrimSeekPreview,
    handleTrimPlayPreview,
    handleTrimPausePreview,
  }
}