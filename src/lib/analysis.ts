import type { AnalysisRegime, CrossfadeCurve, SeamMetrics } from '../api/types'
import { clamp } from './format'

export const MAX_CROSSFADE_MS = 1200
const MAX_FULL_LOOP_CROSSFADE_MS = 8000
export const MIN_CROSSFADE_MS = 5
export const DEFAULT_CROSSFADE_MS = 40
export const MIN_LOOP_GAP_SEC = 0.1
export const VOCAL_CUT_RISK_THRESHOLD = 0.25
const VOCAL_CUT_HIGH_THRESHOLD = 0.45
export const VOCAL_RISK_BOUNDARY_TOLERANCE_SEC = 0.04
export const DEFAULT_AUDITION_LEAD_SEC = 2.5

// Matches Rust CrossfadeCurve weights: EqualPower uses quarter-sine/cosine;
// ConstantGain uses a Hann raised-cosine S-curve so outgoing + incoming sum to 1.
export function computeCrossfadeGuideGain(
  u: number,
  curve: CrossfadeCurve,
  incoming: boolean,
): number {
  const clamped = clamp(u, 0, 1)
  if (curve === 'equalPower') {
    return incoming ? Math.sin(clamped * Math.PI * 0.5) : Math.cos(clamped * Math.PI * 0.5)
  }
  return incoming ? 0.5 - 0.5 * Math.cos(clamped * Math.PI) : 0.5 + 0.5 * Math.cos(clamped * Math.PI)
}

const EIGHTH_NOTE_METERS = new Set([6, 7, 9, 11, 12])

export type SeamMetricTone = 'is-good' | 'is-mid' | 'is-bad' | ''

export function computeMaxCrossfadeMs(start: number, end: number, fullTrack = false): number {
  const rawSpan = end - start
  const span = Number.isFinite(rawSpan) ? Math.max(MIN_LOOP_GAP_SEC, rawSpan) : MIN_LOOP_GAP_SEC
  const ceiling = fullTrack ? MAX_FULL_LOOP_CROSSFADE_MS : MAX_CROSSFADE_MS
  return Math.min(ceiling, Math.max(20, Math.floor(span * 450)))
}

export function toPercent(value: number): number {
  if (!Number.isFinite(value)) return 0
  const normalized = Math.abs(value) <= 1.001 ? value * 100 : value
  return Math.round(clamp(normalized, 0, 100))
}

export function hasVocalCutRisk(metrics: SeamMetrics | null | undefined): boolean {
  return (
    metrics != null &&
    Number.isFinite(metrics.vocalCutRisk) &&
    metrics.vocalCutRisk >= VOCAL_CUT_RISK_THRESHOLD
  )
}

export function classifyVocalCutRisk(value: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  if (value < VOCAL_CUT_RISK_THRESHOLD) return 'is-good'
  if (value <= VOCAL_CUT_HIGH_THRESHOLD) return 'is-mid'
  return 'is-bad'
}

export function isWithinVocalRiskTolerance(
  start: number,
  end: number,
  originStart: number,
  originEnd: number,
): boolean {
  // Small epsilon absorbs IEEE-754 drift across repeated millisecond nudges.
  const eps = 1e-6
  return (
    Math.abs(start - originStart) <= VOCAL_RISK_BOUNDARY_TOLERANCE_SEC + eps &&
    Math.abs(end - originEnd) <= VOCAL_RISK_BOUNDARY_TOLERANCE_SEC + eps
  )
}

// 8 formats as 8/4 (a double-bar cycle); only meters in EIGHTH_NOTE_METERS use /8.
export function formatTimeSignature(beatsPerBar: number | null | undefined): string {
  if (beatsPerBar == null || !Number.isFinite(beatsPerBar)) return ''
  const n = Math.round(beatsPerBar)
  if (n < 1) return ''
  return `${n}/${EIGHTH_NOTE_METERS.has(n) ? 8 : 4}`
}

// Backend still populates uniform marker ticks in beatlessContinuous mode; hide the grid.
export function shouldRenderBeatGrid(
  regime: AnalysisRegime | null | undefined,
  beatTimes: readonly number[],
): boolean {
  return regime !== 'beatlessContinuous' && beatTimes.length > 0
}

export function isBarlineBeat(
  beatIndex: number,
  beatsPerBar: number | null | undefined,
  downbeatOffset?: number | null,
): boolean {
  if (!Number.isInteger(beatIndex) || beatIndex < 0) return false
  const stride = Math.max(
    1,
    beatsPerBar != null && Number.isFinite(beatsPerBar) ? Math.round(beatsPerBar) : 4,
  )
  const offset =
    downbeatOffset != null && Number.isFinite(downbeatOffset) ? Math.round(downbeatOffset) : 0
  return beatIndex % stride === ((offset % stride) + stride) % stride
}
