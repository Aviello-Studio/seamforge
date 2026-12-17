import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  auditionSeam,
  getPlaybackState,
  isTauriRuntime,
  parseBackendError,
  pausePlayback,
  playLoop,
  playTrimPreview,
  seekPlayback,
} from '../api/backend'
import type { CrossfadeCurve, PlaybackMode, PlaybackState } from '../api/types'
import { DEFAULT_AUDITION_LEAD_SEC } from './analysis'
import { clamp } from './format'
import { useI18n } from './i18n'
import { createPlayheadStore, type PlayheadStore } from './playheadStore'
import { createRequestSeq } from './requestSeq'
import { useVolumeControl } from './useVolumeControl'

// Matches Rust playback::engine::MAX_AUDITION_DURATION_FRAC (0.45).
const MAX_AUDITION_DURATION_FRAC = 0.45
const MAX_CONSECUTIVE_POLL_ERRORS = 5

export function defaultAuditionPoint(
  loopStart: number,
  loopEnd: number,
  crossfadeMs = 0,
): number {
  const leadSec = Math.max(DEFAULT_AUDITION_LEAD_SEC, crossfadeMs / 1000 + 2.0)
  return Math.max(
    loopStart,
    loopEnd - Math.min(leadSec, (loopEnd - loopStart) * MAX_AUDITION_DURATION_FRAC),
  )
}

export interface PlaybackTransportOptions {
  playheadStore?: PlayheadStore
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
  setStatus: (next: string | ((prev: string) => string)) => void
  flashStatus: (text: string, durationMs: number) => void
}

export interface PlaybackTransport {
  isPlaying: boolean
  playbackMode: PlaybackMode
  audioAvailable: boolean
  audioError: string | null
  volume: number
  muted: boolean
  playheadStore: PlayheadStore
  applyPlaybackState: (state: PlaybackState) => void
  /** Live ref read for async flows that need current playback state after an await. */
  isPlayingNow: () => boolean
  /** Starts loop playback from `fromSec`, guarded by playSeq against stale resolutions. */
  playLoopFrom: (fromSec: number) => Promise<boolean>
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

// Owns playback state, the push-based playhead store, the backend state poll, volume persistence,
// and trim-preview seek plumbing.
export function usePlaybackTransport(options: PlaybackTransportOptions): PlaybackTransport {
  const { t } = useI18n()
  const [isPlaying, setIsPlaying] = useState(false)
  const [playbackMode, setPlaybackMode] = useState<PlaybackMode>('idle')
  const [audioAvailable, setAudioAvailable] = useState(true)
  const [audioError, setAudioError] = useState<string | null>(null)
  const { volume, muted, handleChangeVolume, handleToggleMute } = useVolumeControl()

  const [playheadStore] = useState(() => options.playheadStore ?? createPlayheadStore(0, 0))
  const [seekSeq] = useState(createRequestSeq)
  const [playSeq] = useState(createRequestSeq)
  const pendingTrimSeekRef = useRef<number | null>(null)
  const trimSeekInFlightRef = useRef(false)

  const optionsRef = useRef(options)
  const labelsRef = useRef(t)
  const isPlayingRef = useRef(isPlaying)
  const playbackModeRef = useRef(playbackMode)

  useLayoutEffect(() => {
    optionsRef.current = options
    labelsRef.current = t
    isPlayingRef.current = isPlaying
    playbackModeRef.current = playbackMode
  }, [isPlaying, options, playbackMode, t])

  const applyPlaybackState = useCallback(
    (state: PlaybackState) => {
      seekSeq.invalidate()
      setIsPlaying(state.playing)
      setPlaybackMode(state.mode)
      setAudioAvailable(state.audioAvailable)
      setAudioError(state.audioError ?? null)
      playheadStore.set(state.positionSec, state.loopOffsetSec)
    },
    [playheadStore, seekSeq],
  )

  const bumpSeekSeq = useCallback(() => {
    seekSeq.invalidate()
  }, [seekSeq])

  const resetTransport = useCallback(() => {
    pendingTrimSeekRef.current = null
    playSeq.invalidate()
    seekSeq.invalidate()
    setIsPlaying(false)
    setPlaybackMode('idle')
  }, [playSeq, seekSeq])

  const isPlayingNow = useCallback(() => isPlayingRef.current, [])

  const playLoopFrom = useCallback(
    async (fromSec: number): Promise<boolean> => {
      if (!optionsRef.current.hasAudio) return false
      const seq = playSeq.next()
      try {
        const state = await playLoop(fromSec)
        if (!playSeq.isCurrent(seq) || !optionsRef.current.hasAudio) return false
        applyPlaybackState(state)
        return true
      } catch (error) {
        if (playSeq.isCurrent(seq)) {
          optionsRef.current.setStatus(
            `${labelsRef.current.errorPlaybackPrefix}: ${parseBackendError(error).message}`,
          )
        }
        return false
      }
    },
    [applyPlaybackState, playSeq],
  )

  // Poll playback position into playheadStore so playback never re-renders the React tree per tick.
  // Pauses while the window/tab is hidden and resumes immediately on visibilitychange.
  useEffect(() => {
    if (!isPlaying || !isTauriRuntime()) return
    let stopped = false
    let timerId: number | null = null
    let inFlight = false
    let consecutiveErrors = 0

    const clearTimer = () => {
      if (timerId !== null) {
        window.clearTimeout(timerId)
        timerId = null
      }
    }

    const scheduleNext = () => {
      if (stopped || document.hidden || timerId !== null) return
      timerId = window.setTimeout(() => {
        timerId = null
        void poll()
      }, 24)
    }

    const poll = async () => {
      if (stopped || document.hidden || inFlight) return
      inFlight = true
      const seqBefore = seekSeq.peek()
      try {
        const state = await getPlaybackState()
        consecutiveErrors = 0
        if (stopped) return
        setAudioAvailable(state.audioAvailable)
        setAudioError(state.audioError ?? null)
        // Skip applying stale positions when a user seek or state change occurred mid-poll.
        if (seekSeq.isCurrent(seqBefore)) {
          playheadStore.set(state.positionSec, state.loopOffsetSec)
          if (!state.playing) {
            setIsPlaying(false)
            setPlaybackMode(state.mode)
            return
          }
        }
      } catch (error) {
        if (!stopped) {
          consecutiveErrors += 1
          if (consecutiveErrors === MAX_CONSECUTIVE_POLL_ERRORS) {
            optionsRef.current.setStatus(
              `${labelsRef.current.errorPlaybackPrefix}: ${parseBackendError(error).message}`,
            )
          }
        }
      } finally {
        inFlight = false
      }
      if (!stopped && !document.hidden) {
        scheduleNext()
      }
    }

    const onVisibilityChange = () => {
      if (document.hidden) {
        clearTimer()
      } else if (!stopped) {
        clearTimer()
        void poll()
      }
    }

    document.addEventListener('visibilitychange', onVisibilityChange)
    if (!document.hidden) {
      void poll()
    }
    return () => {
      stopped = true
      clearTimer()
      document.removeEventListener('visibilitychange', onVisibilityChange)
    }
  }, [isPlaying, playheadStore, seekSeq])

  const ensureSeamSynced = async (opts: PlaybackTransportOptions): Promise<boolean> => {
    if (!opts.isSeamRenderPending()) return true
    return opts.syncSeamNow(opts.start, opts.end, opts.effectiveCrossfadeMs, opts.curve)
  }

  const handleTogglePlay = useCallback(async () => {
    const opts = optionsRef.current
    if (!opts.hasAudio) return
    const seq = playSeq.next()
    try {
      if (isPlayingRef.current && playbackModeRef.current === 'loop') {
        const state = await pausePlayback()
        if (!playSeq.isCurrent(seq)) return
        applyPlaybackState(state)
      } else {
        if (!(await ensureSeamSynced(opts))) return
        if (!playSeq.isCurrent(seq) || !optionsRef.current.hasAudio) return
        const liveOpts = optionsRef.current
        const curPos = playheadStore.get().positionSec
        const from =
          curPos >= liveOpts.start && curPos < liveOpts.end
            ? curPos
            : defaultAuditionPoint(liveOpts.start, liveOpts.end, liveOpts.effectiveCrossfadeMs)
        const state = await playLoop(from)
        if (!playSeq.isCurrent(seq) || !optionsRef.current.hasAudio) return
        applyPlaybackState(state)
      }
    } catch (error) {
      if (playSeq.isCurrent(seq)) {
        optionsRef.current.setStatus(
          `${labelsRef.current.errorPlaybackPrefix}: ${parseBackendError(error).message}`,
        )
      }
    }
  }, [applyPlaybackState, playSeq, playheadStore])

  const handleAuditionSeam = useCallback(async () => {
    const opts = optionsRef.current
    if (!opts.hasAudio) return
    const seq = playSeq.next()
    try {
      if (!(await ensureSeamSynced(opts))) return
      if (!playSeq.isCurrent(seq) || !optionsRef.current.hasAudio) return
      const auditionLeadSec = Math.max(
        DEFAULT_AUDITION_LEAD_SEC,
        opts.effectiveCrossfadeMs / 1000 + 2.0,
      )
      const state = await auditionSeam(auditionLeadSec)
      if (!playSeq.isCurrent(seq) || !optionsRef.current.hasAudio) return
      applyPlaybackState(state)
      optionsRef.current.setStatus('')
    } catch (error) {
      if (playSeq.isCurrent(seq)) {
        optionsRef.current.flashStatus(
          `${labelsRef.current.errorAuditionPrefix}: ${parseBackendError(error).message}`,
          4500,
        )
      }
    }
  }, [applyPlaybackState, playSeq])

  const handleSeek = useCallback(
    async (timeSec: number) => {
      const opts = optionsRef.current
      if (!opts.hasAudio) return
      const clamped = clamp(timeSec, opts.start, opts.end)
      const seq = seekSeq.next()
      playheadStore.set(clamped, clamp(clamped - opts.start, 0, Math.max(0, opts.loopDuration)))
      if (isPlayingRef.current && playbackModeRef.current === 'loop') {
        try {
          const state = await seekPlayback(clamped)
          if (seekSeq.isCurrent(seq)) {
            playheadStore.set(state.positionSec, state.loopOffsetSec)
          }
        } catch (error) {
          optionsRef.current.setStatus(
            `${labelsRef.current.errorPlaybackPrefix}: ${parseBackendError(error).message}`,
          )
        }
      }
    },
    [playheadStore, seekSeq],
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
          playheadStore.set(state.positionSec, state.loopOffsetSec)
        }
      }
    } catch (error) {
      pendingTrimSeekRef.current = null
      optionsRef.current.setStatus(
        `${labelsRef.current.errorPlaybackPrefix}: ${parseBackendError(error).message}`,
      )
    } finally {
      trimSeekInFlightRef.current = false
    }
  }, [playheadStore, seekSeq])

  const handleTrimSeekPreview = useCallback(
    (positionSec: number) => {
      seekSeq.invalidate()
      playheadStore.set(positionSec)
      if (isPlayingRef.current && playbackModeRef.current === 'trim') {
        pendingTrimSeekRef.current = positionSec
        void flushPendingTrimSeek()
      }
    },
    [flushPendingTrimSeek, playheadStore, seekSeq],
  )

  const handleTrimPlayPreview = useCallback(
    async (trimStart: number, trimEnd: number, fromSec?: number) => {
      const seq = playSeq.next()
      try {
        pendingTrimSeekRef.current = null
        const state = await playTrimPreview(trimStart, trimEnd, fromSec ?? trimStart)
        if (!playSeq.isCurrent(seq)) return
        applyPlaybackState(state)
      } catch (error) {
        if (playSeq.isCurrent(seq)) {
          optionsRef.current.setStatus(
            `${labelsRef.current.errorAuditionPrefix}: ${parseBackendError(error).message}`,
          )
        }
      }
    },
    [applyPlaybackState, playSeq],
  )

  const handleTrimPausePreview = useCallback(async () => {
    const pSeq = playSeq.next()
    const seq = seekSeq.next()
    try {
      pendingTrimSeekRef.current = null
      const state = await pausePlayback()
      if (!playSeq.isCurrent(pSeq)) return
      setIsPlaying(state.playing)
      setPlaybackMode(state.mode)
      setAudioAvailable(state.audioAvailable)
      setAudioError(state.audioError ?? null)
      // Keep any newer user-driven playhead move (such as dragging a trim boundary) intact.
      if (seekSeq.isCurrent(seq)) {
        playheadStore.set(state.positionSec, state.loopOffsetSec)
      }
    } catch (error) {
      if (!playSeq.isCurrent(pSeq)) return
      seekSeq.invalidate()
      setIsPlaying(false)
      optionsRef.current.setStatus(
        `${labelsRef.current.errorPlaybackPrefix}: ${parseBackendError(error).message}`,
      )
    }
  }, [playSeq, playheadStore, seekSeq])

  return {
    isPlaying,
    playbackMode,
    audioAvailable,
    audioError,
    volume,
    muted,
    playheadStore,
    applyPlaybackState,
    isPlayingNow,
    playLoopFrom,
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
