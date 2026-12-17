import { clamp } from './format'

export function clampCueSec(sec: number, duration: number): number {
  if (!Number.isFinite(duration) || duration <= 0) return 0
  const minTail = Math.min(1, duration * 0.1)
  return clamp(sec, 0, Math.max(0, duration - minTail))
}

function findNearestBeatIndex(timeSec: number, beatTimes: readonly number[]): number {
  let lo = 0
  let hi = beatTimes.length - 1
  while (lo < hi) {
    const mid = (lo + hi) >> 1
    if (beatTimes[mid] < timeSec) lo = mid + 1
    else hi = mid
  }
  if (lo > 0 && Math.abs(beatTimes[lo - 1] - timeSec) <= Math.abs(beatTimes[lo] - timeSec)) {
    return lo - 1
  }
  return lo
}

function estimateLocalBeatPeriod(idx: number, beatTimes: readonly number[]): number {
  if (beatTimes.length < 2) return 0.5
  const period =
    idx > 0 ? beatTimes[idx] - beatTimes[idx - 1] : beatTimes[idx + 1] - beatTimes[idx]
  return Number.isFinite(period) && period > 0.15 && period < 2.0 ? period : 0.5
}

export function snapTimeToBeats(
  timeSec: number,
  beatTimes: readonly number[],
  maxSnapSec?: number,
): number {
  if (beatTimes.length === 0 || !Number.isFinite(timeSec)) return timeSec
  const idx = findNearestBeatIndex(timeSec, beatTimes)
  const nearest = beatTimes[idx]
  const period = estimateLocalBeatPeriod(idx, beatTimes)
  const threshold = maxSnapSec ?? clamp(period * 0.55, 0.25, 0.65)
  return Math.abs(nearest - timeSec) <= threshold ? nearest : timeSec
}

export function nudgeCueByBars(
  currentSec: number,
  deltaBars: number,
  beatTimes: readonly number[],
  bpm: number | null,
  duration: number,
): number {
  const safeBpm = bpm && Number.isFinite(bpm) && bpm > 40 ? bpm : 120
  const barSec = 4 * (60 / safeBpm)
  if (beatTimes.length >= 2) {
    const idx = findNearestBeatIndex(currentSec, beatTimes)
    const targetIdx = idx + deltaBars * 4
    if (targetIdx >= 0 && targetIdx < beatTimes.length) {
      return clampCueSec(beatTimes[targetIdx], duration)
    }
    const localBar = estimateLocalBeatPeriod(idx, beatTimes) * 4
    return clampCueSec(currentSec + deltaBars * localBar, duration)
  }
  return clampCueSec(currentSec + deltaBars * barSec, duration)
}
