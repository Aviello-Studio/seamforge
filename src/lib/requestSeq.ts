// Shared "stale operation" counter. Every async flow bumps the id when it starts an operation
// or invalidates in-flight work, and compares the captured id before applying a result so
// out-of-order responses (old drags, cancelled analyses, late polls) are dropped instead of
// overwriting newer state. Used by seam sync, analysis runs, and playback seeks.
export interface RequestSeq {
  /** Start a new operation and return its id. */
  next: () => number
  /** Current id without consuming a new one. */
  peek: () => number
  /** True when the id still owns the flow (nothing newer started or invalidated since). */
  isCurrent: (id: number) => boolean
  /** Invalidate everything in flight; returns the new id. */
  invalidate: () => number
}

export function createRequestSeq(): RequestSeq {
  let current = 0
  return {
    next: () => ++current,
    peek: () => current,
    isCurrent: (id) => id === current,
    invalidate: () => ++current,
  }
}