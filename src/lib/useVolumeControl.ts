import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauriRuntime, setPlaybackVolume } from '../api/backend'
import { clamp } from './format'

const VOLUME_STORAGE_KEY = 'seamforge.volume'
const MUTED_STORAGE_KEY = 'seamforge.muted'

function readStorage(key: string): string | null {
  try {
    return window.localStorage.getItem(key)
  } catch {
    return null
  }
}

function writeStorage(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value)
  } catch {
    // Ignore storage quota or restricted-context failures.
  }
}

function readSavedVolume(): number {
  const saved = readStorage(VOLUME_STORAGE_KEY)
  const parsed = saved === null ? Number.NaN : Number(saved)
  return Number.isFinite(parsed) ? clamp(parsed, 0, 1) : 0.85
}

function readSavedMuted(): boolean {
  return readStorage(MUTED_STORAGE_KEY) === '1'
}

export function useVolumeControl() {
  const [volume, setVolume] = useState<number>(readSavedVolume)
  const [muted, setMuted] = useState<boolean>(readSavedMuted)

  const inFlightRef = useRef(false)
  const pendingGainRef = useRef<number | null>(null)
  const lastSentGainRef = useRef<number | null>(null)
  const unmountedRef = useRef(false)

  useEffect(() => {
    unmountedRef.current = false
    return () => {
      unmountedRef.current = true
      pendingGainRef.current = null
    }
  }, [])

  const flushVolume = useCallback(async () => {
    if (inFlightRef.current) return
    inFlightRef.current = true
    try {
      while (!unmountedRef.current && pendingGainRef.current !== null) {
        const nextGain = pendingGainRef.current
        pendingGainRef.current = null
        if (lastSentGainRef.current === nextGain) continue
        try {
          await setPlaybackVolume(nextGain)
          lastSentGainRef.current = nextGain
        } catch {
          // Ignore audio output errors while leaving lastSentGainRef unchanged for retries.
        }
      }
    } finally {
      inFlightRef.current = false
      if (!unmountedRef.current && pendingGainRef.current !== null) {
        void flushVolume()
      }
    }
  }, [])

  const handleChangeVolume = useCallback((nextVolume: number) => {
    const clamped = clamp(nextVolume, 0, 1)
    setVolume(clamped)
    if (clamped > 0) setMuted(false)
  }, [])

  const handleToggleMute = useCallback(() => {
    if (muted) {
      setMuted(false)
      if (volume <= 0.001) setVolume(0.5)
    } else {
      setMuted(true)
    }
  }, [muted, volume])

  // Coalesce rapid slider drags to latest-wins while guaranteeing the final value flushes.
  useEffect(() => {
    if (!isTauriRuntime()) return
    const effectiveGain = muted ? 0 : volume
    if (
      lastSentGainRef.current === effectiveGain &&
      !inFlightRef.current &&
      pendingGainRef.current === null
    ) {
      return
    }
    pendingGainRef.current = effectiveGain
    void flushVolume()
  }, [flushVolume, muted, volume])

  useEffect(() => {
    writeStorage(VOLUME_STORAGE_KEY, volume.toFixed(2))
  }, [volume])

  useEffect(() => {
    writeStorage(MUTED_STORAGE_KEY, muted ? '1' : '0')
  }, [muted])

  return {
    volume,
    muted,
    handleChangeVolume,
    handleToggleMute,
  }
}
