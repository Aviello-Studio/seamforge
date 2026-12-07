import type { AnalysisRegime, SeamMetrics } from '../api/types'
import { clamp } from './format'

export const MAX_CROSSFADE_MS = 1200
export const MIN_CROSSFADE_MS = 5

const EIGHTH_NOTE_METERS = new Set([6, 7, 9, 11, 12])
const EMPTY_METRIC: FormattedSeamMetric = { label: '—', tone: '' }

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

export function computeMaxCrossfadeMs(start: number, end: number): number {
  const rawSpan = end - start
  const span = Number.isFinite(rawSpan) ? Math.max(0.1, rawSpan) : 0.1
  return Math.min(MAX_CROSSFADE_MS, Math.max(20, Math.floor(span * 450)))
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

function classifyLowerBetter(value: number, goodMax: number, midMax: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  if (value <= goodMax) return 'is-good'
  if (value <= midMax) return 'is-mid'
  return 'is-bad'
}

export function classifySubBassCorr(value: number): SeamMetricTone {
  if (!Number.isFinite(value)) return ''
  if (value >= 0.7) return 'is-good'
  if (value >= 0.35) return 'is-mid'
  return 'is-bad'
}

export function classifyEnergyJumpDb(value: number): SeamMetricTone {
  return classifyLowerBetter(Math.abs(value), 1.2, 3.0)
}

export function classifySpectralDist(value: number): SeamMetricTone {
  return classifyLowerBetter(value, 0.15, 0.35)
}

export function classifyVocalCutRisk(value: number): SeamMetricTone {
  return classifyLowerBetter(value, 0.2, 0.45)
}

export function classifyBeatJitterMs(value: number): SeamMetricTone {
  return classifyLowerBetter(Math.abs(value), 12, 28)
}

export function classifyBarPhaseErr(value: number): SeamMetricTone {
  return classifyLowerBetter(Math.abs(Math.round(value)), 0, 1)
}

function formatMetric(
  value: number,
  enabled: boolean,
  formatLabel: (v: number) => string,
  classify: (v: number) => SeamMetricTone,
): FormattedSeamMetric {
  if (!enabled || !Number.isFinite(value)) return EMPTY_METRIC
  return { label: formatLabel(value), tone: classify(value) }
}

export function formatSeamMetricsTelemetry(
  metrics: SeamMetrics | null | undefined,
  regime: AnalysisRegime | null | undefined,
  units: { db: string; ms: string; beats: string },
): SeamTelemetryPresentation {
  if (!metrics) {
    return {
      subBassCorr: EMPTY_METRIC,
      energyJumpDb: EMPTY_METRIC,
      spectralDist: EMPTY_METRIC,
      vocalCutRisk: EMPTY_METRIC,
      beatJitterMs: EMPTY_METRIC,
      barPhaseErr: EMPTY_METRIC,
    }
  }

  const hasRhythm = regime !== 'beatlessContinuous'

  return {
    subBassCorr: formatMetric(
      metrics.subBassCorr,
      true,
      (v) => `${Math.round(clamp(v * 100, -100, 100))}%`,
      classifySubBassCorr,
    ),
    energyJumpDb: formatMetric(
      metrics.energyJumpDb,
      true,
      (v) => `${Math.abs(v).toFixed(1)} ${units.db}`,
      classifyEnergyJumpDb,
    ),
    spectralDist: formatMetric(
      metrics.spectralDist,
      true,
      (v) => `${Math.round(clamp(v * 100, 0, 100))}%`,
      classifySpectralDist,
    ),
    vocalCutRisk: formatMetric(
      metrics.vocalCutRisk,
      true,
      (v) => `${Math.round(clamp(v * 100, 0, 100))}%`,
      classifyVocalCutRisk,
    ),
    beatJitterMs: formatMetric(
      metrics.beatJitterMs,
      hasRhythm,
      (v) => {
        const abs = Math.abs(v)
        return `${abs < 10 ? abs.toFixed(1) : Math.round(abs)} ${units.ms}`
      },
      classifyBeatJitterMs,
    ),
    barPhaseErr: formatMetric(
      metrics.barPhaseErr,
      hasRhythm,
      (v) => `${Math.max(0, Math.round(v))} ${units.beats}`,
      classifyBarPhaseErr,
    ),
  }
}
