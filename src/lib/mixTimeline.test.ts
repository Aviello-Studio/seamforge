import { describe, expect, it } from 'vitest'
import {
  buildTransitionTimeline,
  transitionCurveProgress,
  transitionDeckAPlayhead,
  transitionDeckBPlayhead,
  transitionSeekFromDeckA,
  transitionSeekFromDeckB,
} from './mixTimeline'
import { clampCueSec, nudgeCueByBars, snapTimeToBeats } from './transitionCues'

describe('mixTimeline playhead & seek mapping', () => {
  it('maps Transition playhead and click-seek across Track A, dual-deck overlap, and Track B', () => {
    const tl = buildTransitionTimeline(
      30,
      32,
      {
        id: 1,
        exitASec: 20,
        entryBSec: 4,
        overlapSec: 6,
        overlapBars: 4,
        style: 'eqBassSwap',
        targetBpm: 120,
        speedRatioB: 1,
        pitchShiftB: 0,
        confidence: 90,
        harmonicCompatibility: 0.9,
        camelotDistance: 0,
        vocalClashRisk: 0.1,
        tempoMatchScore: 1,
      },
      {
        curveALow: [],
        curveBLow: [],
        curveAMidHigh: [],
        curveBMidHigh: [],
        transitionStartSec: 20,
        transitionEndSec: 26,
        totalDurationSec: 48,
        loudnessGainBDb: 0,
      },
    )

    expect(transitionDeckAPlayhead(tl, 12)).toBeCloseTo(12, 5)
    expect(transitionDeckBPlayhead(tl, 12)).toBeNull()
    expect(transitionCurveProgress(tl, 12)).toBeNull()

    expect(transitionDeckAPlayhead(tl, 23)).toBeCloseTo(23, 5)
    expect(transitionDeckBPlayhead(tl, 23)).toBeCloseTo(7, 5)
    expect(transitionCurveProgress(tl, 23)).toBeCloseTo(0.5, 5)

    expect(transitionDeckAPlayhead(tl, 37)).toBeNull()
    expect(transitionDeckBPlayhead(tl, 37)).toBeCloseTo(21, 5)

    expect(transitionSeekFromDeckA(tl, 10)).toBeCloseTo(10, 5)
    expect(transitionSeekFromDeckA(tl, 23)).toBeCloseTo(23, 5)
    expect(transitionSeekFromDeckB(tl, 7)).toBeCloseTo(23, 5)
    expect(transitionSeekFromDeckB(tl, 21)).toBeCloseTo(37, 5)
  })

  it('matches transition tempo-ramp integral and honors manual cue overrides', () => {
    const endSpeedA = 120 / 128
    const ovOut = (30 * Math.log(endSpeedA)) / (endSpeedA - 1)
    const rtl = buildTransitionTimeline(
      90,
      90,
      {
        id: 1,
        exitASec: 40,
        entryBSec: 8,
        overlapSec: 30,
        overlapBars: 16,
        style: 'eqBassSwap',
        targetBpm: 120,
        speedRatioB: 128 / 120,
        pitchShiftB: 0,
        confidence: 90,
        harmonicCompatibility: 0.9,
        camelotDistance: 0,
        vocalClashRisk: 0.1,
        tempoMatchScore: 0.95,
      },
      {
        curveALow: [],
        curveBLow: [],
        curveAMidHigh: [],
        curveBMidHigh: [],
        transitionStartSec: 40,
        transitionEndSec: 40 + ovOut,
        totalDurationSec: 40 + ovOut + 50,
        loudnessGainBDb: 0,
      },
      true,
      { exitASec: 46, entryBSec: 12, useLiveExitA: true },
    )
    expect(rtl.exitA).toBeCloseTo(46, 5)
    expect(rtl.entryB).toBeCloseTo(12, 5)
    expect(rtl.ovA).toBeCloseTo(30, 3)
    expect(rtl.ovB).toBeCloseTo(32, 3)
  })
})

describe('transitionCues helpers', () => {
  it('snaps to nearest beat within threshold and leaves distant or empty grids untouched', () => {
    const beats = [0.5, 1.0, 1.5, 2.0, 2.5, 3.0]
    expect(snapTimeToBeats(1.42, beats)).toBeCloseTo(1.5, 5)
    expect(snapTimeToBeats(1.58, beats)).toBeCloseTo(1.5, 5)
    expect(snapTimeToBeats(8.0, beats)).toBeCloseTo(8.0, 5)
    expect(snapTimeToBeats(1.42, [])).toBeCloseTo(1.42, 5)
  })

  it('nudges cue by ±1 bar along beat grid or BPM fallback and clamps cleanly', () => {
    const beats = Array.from({ length: 16 }, (_, i) => i * 0.5)
    expect(nudgeCueByBars(2.0, 1, beats, 120, 20)).toBeCloseTo(4.0, 5)
    expect(nudgeCueByBars(4.0, -1, beats, 120, 20)).toBeCloseTo(2.0, 5)
    expect(nudgeCueByBars(1.0, -1, beats, 120, 20)).toBeCloseTo(0, 5)
    expect(nudgeCueByBars(10.0, 1, [], 120, 20)).toBeCloseTo(12.0, 5)
    expect(clampCueSec(19.9, 20)).toBeCloseTo(19.0, 5)
  })
})
