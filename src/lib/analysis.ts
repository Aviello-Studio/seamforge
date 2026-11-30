import type { AnalysisRegime, SeamMetrics } from '../api/types'
import { clamp } from './format'

export const MAX_CROSSFADE_MS = 1200
export const MIN_CROSSFADE_MS = 5

const EIGHTH_NOTE_METERS = new Set([6, 7, 9, 11, 12])

export type SeamMetricTone = 'is-good' | 'is-mid' | 'is-bad' | ''

export interface FormattedSeamMetric {
  label: string
  tone: SeamMetricTone
}

export interface SeamTelemetryPresentation {
  subBassCorr: FormattedSeamMetric
  energyJumpDb: FormattedSeamMetric
  spectralDist: FormattedSeamMetric
  vocalCutRisk: FormattedSeamMetric
  beatJitterMs: FormattedSeamMetric
  barPhaseErr: FormattedSeamMetric
}

/**
 * Compute the maximum allowed crossfade duration (in ms) for a loop region `[start, end]`,
 * capped at `MAX_CROSSFADE_MS` (1200 ms) so ambient and beatless candidates are not truncated.
 */
export function computeMaxCrossfadeMs(start: number, end: number): number {
  const rawSpan = end - start
  const span = Number.isFinite(rawSpan) ? Math.max(0.1, rawSpan) : 0.1
  return Math.min(MAX_CROSSFADE_MS, Math.max(20, Math.floor(span * 450)))
}

/**
 * Format detected beats-per-bar into a musical time signature.
 * Compound/odd eighth-note meters `[6, 7, 9, 11, 12]` format as `${n}/8`;
 * simple/quarter-note meters `[2, 3, 4, 5, 8]` format as `${n}/4`
 * (`8` represents an 8-quarter/double-bar rhythmic cycle).
 */
export function formatTimeSignature(beatsPerBar: number | null | undefined): string {
  if (beatsPerBar === null || beatsPerBar === undefined || !Number.isFinite(beatsPerBar)) {
    return ''
  }
  const n = Math.round(beatsPerBar)
  if (n < 1) return ''
  const denominator = EIGHTH_NOTE_METERS.has(n) ? 8 : 4
  return `${n}/${denominator}`
}

/**
 * Beat and bar grid lines are suppressed in `beatlessContinuous` mode even when the backend
 * populates uniform marker ticks in `beatTimes`.
 */
export function shouldRenderBeatGrid(
  regime: AnalysisRegime | null | undefined,
  beatTimes: readonly number[],
): boolean {
  return regime !== 'beatlessContinuous' && beatTimes.length > 0
}

/**
 * Return true when `beatIndex` falls on a bar downbeat given `beatsPerBar` and `downbeatOffset`.
 */
export function isBarlineBeat(
  beatIndex: number,
  beatsPerBar: number | null | undefined,
  downbeatOffset?: number | null,
): boolean {
  if (!Number.isInteger(beatIndex) || beatIndex < 0) {
    return false
  }
  const rawStride = beatsPerBar !== null && beatsPerBar !== undefined && Number.isFinite(beatsPerBar)
    ? Math.round(beatsPerBar)
    : 4
  const stride = Math.max(1, rawStride)
  const rawOffset =
    downbeatOffset !== null && downbeatOffset !== undefined && Number.isFinite(downbeatOffset)
      ? Math.round(downbeatOffset)
      : 0
  const offsetMod = ((rawOffset % stride) + stride) % stride
  return beatIndex % stride === offsetMod
}

export function classifySubBassCorr(value: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  if (value >= 0.7) return 'is-good'
  if (value >= 0.35) return 'is-mid'
  return 'is-bad'
}

export function classifyEnergyJumpDb(value: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  const absDb = Math.abs(value)
  if (absDb <= 1.2) return 'is-good'
  if (absDb <= 3.0) return 'is-mid'
  return 'is-bad'
}

export function classifySpectralDist(value: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  if (value <= 0.15) return 'is-good'
  if (value <= 0.35) return 'is-mid'
  return 'is-bad'
}

export function classifyVocalCutRisk(value: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  if (value <= 0.2) return 'is-good'
  if (value <= 0.45) return 'is-mid'
  return 'is-bad'
}

export function classifyBeatJitterMs(value: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  const absMs = Math.abs(value)
  if (absMs <= 12) return 'is-good'
  if (absMs <= 28) return 'is-mid'
  return 'is-bad'
}

export function classifyBarPhaseErr(value: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  const err = Math.abs(Math.round(value))
  if (err === 0) return 'is-good'
  if (err <= 1) return 'is-mid'
  return 'is-bad'
}

export function formatSeamMetricsTelemetry(
  metrics: SeamMetrics | null | undefined,
  regime: AnalysisRegime | null | undefined,
  units: { db: string; ms: string; beats: string },
): SeamTelemetryPresentation {
  if (!metrics) {
    const empty: FormattedSeamMetric = { label: '—', tone: '' }
    return {
      subBassCorr: empty,
      energyJumpDb: empty,
      spectralDist: empty,
      vocalCutRisk: empty,
      beatJitterMs: empty,
      barPhaseErr: empty,
    }
  }

  const isBeatless = regime === 'beatlessContinuous'

  const subBassCorr: FormattedSeamMetric = Number.isFinite(metrics.subBassCorr)
    ? {
        label: `${Math.round(clamp(metrics.subBassCorr * 100, -100, 100))}%`,
        tone: classifySubBassCorr(metrics.subBassCorr),
      }
    : { label: '—', tone: '' }

  const energyJumpDb: FormattedSeamMetric = Number.isFinite(metrics.energyJumpDb)
    ? {
        label: `${Math.abs(metrics.energyJumpDb).toFixed(1)} ${units.db}`,
        tone: classifyEnergyJumpDb(metrics.energyJumpDb),
      }
    : { label: '—', tone: '' }

  const spectralDist: FormattedSeamMetric = Number.isFinite(metrics.spectralDist)
    ? {
        label: `${Math.round(clamp(metrics.spectralDist * 100, 0, 100))}%`,
        tone: classifySpectralDist(metrics.spectralDist),
      }
    : { label: '—', tone: '' }

  const vocalCutRisk: FormattedSeamMetric = Number.isFinite(metrics.vocalCutRisk)
    ? {
        label: `${Math.round(clamp(metrics.vocalCutRisk * 100, 0, 100))}%`,
        tone: classifyVocalCutRisk(metrics.vocalCutRisk),
      }
    : { label: '—', tone: '' }

  const beatJitterMs: FormattedSeamMetric =
    !isBeatless && Number.isFinite(metrics.beatJitterMs)
      ? {
          label: `${
            Math.abs(metrics.beatJitterMs) < 10
              ? Math.abs(metrics.beatJitterMs).toFixed(1)
              : Math.round(Math.abs(metrics.beatJitterMs))
          } ${units.ms}`,
          tone: classifyBeatJitterMs(metrics.beatJitterMs),
        }
      : { label: '—', tone: '' }

  const barPhaseErr: FormattedSeamMetric =
    !isBeatless && Number.isFinite(metrics.barPhaseErr)
      ? {
          label: `${Math.max(0, Math.round(metrics.barPhaseErr))} ${units.beats}`,
          tone: classifyBarPhaseErr(metrics.barPhaseErr),
        }
      : { label: '—', tone: '' }

  return {
    subBassCorr,
    energyJumpDb,
    spectralDist,
    vocalCutRisk,
    beatJitterMs,
    barPhaseErr,
  }
}
