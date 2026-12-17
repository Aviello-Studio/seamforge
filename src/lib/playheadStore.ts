import { useEffect } from 'react'

export interface PlayheadSnapshot {
  positionSec: number
  loopOffsetSec: number
}

export interface PlayheadStore {
  get: () => PlayheadSnapshot
  set: (positionSec: number, loopOffsetSec?: number) => void
  subscribe: (listener: () => void) => () => void
}

export function createPlayheadStore(
  initialPositionSec = 0,
  initialLoopOffsetSec = 0,
): PlayheadStore {
  let positionSec = initialPositionSec
  let loopOffsetSec = initialLoopOffsetSec
  const listeners = new Set<() => void>()

  return {
    get: () => ({ positionSec, loopOffsetSec }),
    set: (nextPositionSec: number, nextLoopOffsetSec?: number) => {
      const nextOffset = nextLoopOffsetSec ?? loopOffsetSec
      if (Object.is(positionSec, nextPositionSec) && Object.is(loopOffsetSec, nextOffset)) {
        return
      }
      positionSec = nextPositionSec
      loopOffsetSec = nextOffset
      for (const listener of listeners) {
        listener()
      }
    },
    subscribe: (listener: () => void) => {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
  }
}

export function usePlayheadSubscription(
  store: PlayheadStore | null | undefined,
  onSync: () => void,
): void {
  useEffect(() => {
    if (!store) return
    onSync()
    return store.subscribe(onSync)
  }, [store, onSync])
}
