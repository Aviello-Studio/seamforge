import { describe, expect, it } from 'vitest'
import {
  classifyBarPhaseErr,
  classifyBeatJitterMs,
  classifyEnergyJumpDb,
  classifySpectralDist,
  classifySubBassCorr,
  classifyVocalCutRisk,
  computeMaxCrossfadeMs,
  formatSeamMetricsTelemetry,
  formatTimeSignature,
  isBarlineBeat,
  MAX_CROSSFADE_MS,
  shouldRenderBeatGrid,
} from './analysis'

describe('computeMaxCrossfadeMs', () => {
  it('caps long loops at MAX_CROSSFADE_MS (1200 ms)', () => {
    expect(MAX_CROSSFADE_MS).toBe(1200)
    expect(computeMaxCrossfadeMs(0, 10)).toBe(1200)
    expect(computeMaxCrossfadeMs(1.5, 4.5)).toBe(1200)
  })

  it('scales proportionally for short loops and enforces 20 ms minimum', () => {
    expect(computeMaxCrossfadeMs(2, 3)).toBe(450)
    expect(computeMaxCrossfadeMs(1, 1.5)).toBe(225)
    expect(computeMaxCrossfadeMs(1, 1.02)).toBe(45)
    expect(computeMaxCrossfadeMs(5, 5)).toBe(45)
    expect(computeMaxCrossfadeMs(Number.NaN, 2)).toBe(45)
  })
})

describe('formatTimeSignature', () => {
  it('formats compound and odd meters as /8', () => {
    expect(formatTimeSignature(6)).toBe('6/8')
    expect(formatTimeSignature(7)).toBe('7/8')
    expect(formatTimeSignature(9)).toBe('9/8')
    expect(formatTimeSignature(11)).toBe('11/8')
    expect(formatTimeSignature(12)).toBe('12/8')
  })

  it('formats simple and quarter-note meters consistently as /4', () => {
    expect(formatTimeSignature(2)).toBe('2/4')
    expect(formatTimeSignature(3)).toBe('3/4')
    expect(formatTimeSignature(4)).toBe('4/4')
    expect(formatTimeSignature(5)).toBe('5/4')
    expect(formatTimeSignature(8)).toBe('8/4')
  })

  it('returns empty string for nullish or invalid inputs', () => {
    expect(formatTimeSignature(null)).toBe('')
    expect(formatTimeSignature(undefined)).toBe('')
    expect(formatTimeSignature(0)).toBe('')
    expect(formatTimeSignature(-3)).toBe('')
    expect(formatTimeSignature(Number.NaN)).toBe('')
  })
})

describe('shouldRenderBeatGrid', () => {
  it('suppresses beat grid for beatlessContinuous even when uniform beatTimes exist', () => {
    expect(shouldRenderBeatGrid('beatlessContinuous', [0.5, 1.0, 1.5])).toBe(false)
    expect(shouldRenderBeatGrid('beatlessContinuous', [])).toBe(false)
  })

  it('enables beat grid for metered, elasticRubato, and null regime when beatTimes are non-empty', () => {
    expect(shouldRenderBeatGrid('metered', [0.5, 1.0])).toBe(true)
    expect(shouldRenderBeatGrid('elasticRubato', [0.5, 1.0])).toBe(true)
    expect(shouldRenderBeatGrid(null, [0.5, 1.0])).toBe(true)
    expect(shouldRenderBeatGrid('metered', [])).toBe(false)
  })
})

describe('isBarlineBeat', () => {
  it('aligns barlines with downbeatOffset across 4/4, 7/8, and 11/8', () => {
    const indices = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]

    expect(indices.filter((i) => isBarlineBeat(i, 4, 0))).toEqual([0, 4, 8, 12])
    expect(indices.filter((i) => isBarlineBeat(i, 4, 2))).toEqual([2, 6, 10])
    expect(indices.filter((i) => isBarlineBeat(i, 7, 3))).toEqual([3, 10])
    expect(indices.filter((i) => isBarlineBeat(i, 11, 2))).toEqual([2])
    expect(isBarlineBeat(14, 11, 3)).toBe(true)
  })

  it('handles negative offsets and invalid indices safely', () => {
    expect(isBarlineBeat(3, 4, -1)).toBe(true)
    expect(isBarlineBeat(-1, 4, 0)).toBe(false)
    expect(isBarlineBeat(1.5, 4, 0)).toBe(false)
  })
})

describe('SeamMetrics classifiers and telemetry formatting', () => {
  const units = { db: 'dB', ms: 'ms', beats: 'beats' }

  it('classifies each SeamMetrics field into semantic tones', () => {
    expect(classifySubBassCorr(0.88)).toBe('is-good')
    expect(classifySubBassCorr(0.5)).toBe('is-mid')
    expect(classifySubBassCorr(0.1)).toBe('is-bad')

    expect(classifyEnergyJumpDb(0.4)).toBe('is-good')
    expect(classifyEnergyJumpDb(2.1)).toBe('is-mid')
    expect(classifyEnergyJumpDb(4.5)).toBe('is-bad')

    expect(classifySpectralDist(0.08)).toBe('is-good')
    expect(classifySpectralDist(0.25)).toBe('is-mid')
    expect(classifySpectralDist(0.55)).toBe('is-bad')

    expect(classifyVocalCutRisk(0.05)).toBe('is-good')
    expect(classifyVocalCutRisk(0.3)).toBe('is-mid')
    expect(classifyVocalCutRisk(0.7)).toBe('is-bad')

    expect(classifyBeatJitterMs(4.2)).toBe('is-good')
    expect(classifyBeatJitterMs(18)).toBe('is-mid')
    expect(classifyBeatJitterMs(42)).toBe('is-bad')

    expect(classifyBarPhaseErr(0)).toBe('is-good')
    expect(classifyBarPhaseErr(1)).toBe('is-mid')
    expect(classifyBarPhaseErr(3)).toBe('is-bad')
  })

  it('formats all 6 metrics for metered regime and hides rhythmic fields for beatlessContinuous', () => {
    const sample = {
      subBassCorr: 0.91,
      energyJumpDb: 0.6,
      spectralDist: 0.12,
      vocalCutRisk: 0.34,
      beatJitterMs: 5.4,
      barPhaseErr: 0,
    }

    const metered = formatSeamMetricsTelemetry(sample, 'metered', units)
    expect(metered.subBassCorr).toEqual({ label: '91%', tone: 'is-good' })
    expect(metered.energyJumpDb).toEqual({ label: '0.6 dB', tone: 'is-good' })
    expect(metered.spectralDist).toEqual({ label: '12%', tone: 'is-good' })
    expect(metered.vocalCutRisk).toEqual({ label: '34%', tone: 'is-mid' })
    expect(metered.beatJitterMs).toEqual({ label: '5.4 ms', tone: 'is-good' })
    expect(metered.barPhaseErr).toEqual({ label: '0 beats', tone: 'is-good' })

    const beatless = formatSeamMetricsTelemetry(sample, 'beatlessContinuous', units)
    expect(beatless.subBassCorr).toEqual({ label: '91%', tone: 'is-good' })
    expect(beatless.beatJitterMs).toEqual({ label: '—', tone: '' })
    expect(beatless.barPhaseErr).toEqual({ label: '—', tone: '' })

    const empty = formatSeamMetricsTelemetry(null, 'metered', units)
    expect(empty.subBassCorr).toEqual({ label: '—', tone: '' })
    expect(empty.barPhaseErr).toEqual({ label: '—', tone: '' })
  })
})
