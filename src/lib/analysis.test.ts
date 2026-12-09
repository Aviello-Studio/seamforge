import { describe, expect, it } from 'vitest'
import type { SeamMetrics } from '../api/types'
import {
  classifyVocalCutRisk,
  computeMaxCrossfadeMs,
  DEFAULT_AUDITION_LEAD_SEC,
  DEFAULT_CROSSFADE_MS,
  formatTimeSignature,
  hasVocalCutRisk,
  isBarlineBeat,
  isWithinVocalRiskTolerance,
  MAX_CROSSFADE_MS,
  MIN_CROSSFADE_MS,
  MIN_LOOP_GAP_SEC,
  shouldRenderBeatGrid,
  toPercent,
  VOCAL_CUT_RISK_THRESHOLD,
  VOCAL_RISK_BOUNDARY_TOLERANCE_SEC,
} from './analysis'

describe('shared analysis constants', () => {
  it('exposes canonical crossfade, loop gap, vocal risk, and audition defaults', () => {
    expect(MIN_CROSSFADE_MS).toBe(5)
    expect(DEFAULT_CROSSFADE_MS).toBe(40)
    expect(MAX_CROSSFADE_MS).toBe(1200)
    expect(MIN_LOOP_GAP_SEC).toBe(0.1)
    expect(VOCAL_CUT_RISK_THRESHOLD).toBe(0.25)
    expect(VOCAL_RISK_BOUNDARY_TOLERANCE_SEC).toBe(0.04)
    expect(DEFAULT_AUDITION_LEAD_SEC).toBe(2.5)
  })
})

describe('computeMaxCrossfadeMs', () => {
  it('caps long loops at MAX_CROSSFADE_MS (1200 ms)', () => {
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

describe('toPercent and vocal cut risk helpers', () => {
  const baseMetrics: SeamMetrics = {
    subBassCorr: 0.9,
    energyJumpDb: 0.5,
    spectralDist: 0.1,
    vocalCutRisk: 0.32,
    beatJitterMs: 3.0,
    barPhaseErr: 0,
  }

  it('normalizes 0..1 ratios and raw percentages to clamped integers', () => {
    expect(toPercent(0.884)).toBe(88)
    expect(toPercent(92.4)).toBe(92)
    expect(toPercent(140)).toBe(100)
    expect(toPercent(Number.NaN)).toBe(0)
  })

  it('detects vocal cut risk at >= 0.25 and classifies severity tones', () => {
    expect(hasVocalCutRisk(null)).toBe(false)
    expect(hasVocalCutRisk({ ...baseMetrics, vocalCutRisk: 0.249 })).toBe(false)
    expect(hasVocalCutRisk({ ...baseMetrics, vocalCutRisk: 0.25 })).toBe(true)
    expect(hasVocalCutRisk(baseMetrics)).toBe(true)

    expect(classifyVocalCutRisk(0.1)).toBe('is-good')
    expect(classifyVocalCutRisk(0.32)).toBe('is-mid')
    expect(classifyVocalCutRisk(0.7)).toBe('is-bad')
    expect(classifyVocalCutRisk(Number.NaN)).toBe('')
  })

  it('retains vocal risk within <= 40 ms boundary nudges and clears beyond 40 ms', () => {
    const fourTenMsNudges = 0.1 + 0.01 + 0.01 + 0.01 + 0.01
    expect(isWithinVocalRiskTolerance(fourTenMsNudges, 8.0 - 0.04, 0.1, 8.0)).toBe(true)
    expect(isWithinVocalRiskTolerance(0.141, 8.0, 0.1, 8.0)).toBe(false)
    expect(isWithinVocalRiskTolerance(0.1, 8.041, 0.1, 8.0)).toBe(false)
  })
})
