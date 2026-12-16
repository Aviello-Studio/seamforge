import { describe, expect, it } from 'vitest'
import type { AudioSummary, LoopCandidate } from '../api/types'
import { computeMaxCrossfadeMs, DEFAULT_CROSSFADE_MS } from './analysis'
import { INITIAL_LOOP_SESSION_STATE, loopSessionReducer } from './loopSessionReducer'

const SAMPLE_AUDIO: AudioSummary = {
  fileName: 'track.wav',
  filePath: 'C:/tracks/track.wav',
  sampleRate: 48000,
  channels: 2,
  duration: 12.0,
  bitDepth: 24,
  formatLabel: 'WAV',
  peaks: [[-0.5, 0.5]],
}

const SAMPLE_CANDIDATE: LoopCandidate = {
  id: 3,
  start: 2.0,
  end: 10.0,
  loopDuration: 8.0,
  confidence: 92,
  crossfadeMs: 80,
  curve: 'equalPower',
  bars: 4,
  diagnostics: {
    harmony: 0.9,
    recurrence: 0.9,
    rhythm: 0.9,
    phase: 0.9,
    timbre: 0.9,
  },
  seamMetrics: {
    subBassCorr: 0.9,
    energyJumpDb: 0.3,
    spectralDist: 0.1,
    vocalCutRisk: 0.4,
    beatJitterMs: 2.0,
    barPhaseErr: 0,
  },
  barPhase: 0,
}

describe('loopSessionReducer', () => {
  it('clears isLoadingFile on FILE_LOAD_CANCELLED without touching loadError', () => {
    const loading = loopSessionReducer(INITIAL_LOOP_SESSION_STATE, { type: 'FILE_LOAD_STARTED' })
    expect(loading.isLoadingFile).toBe(true)

    const cancelled = loopSessionReducer(loading, { type: 'FILE_LOAD_CANCELLED' })
    expect(cancelled.isLoadingFile).toBe(false)
    expect(cancelled.loadError).toBeNull()
  })

  it('resets loop bounds and clamps crossfade within computeMaxCrossfadeMs on TRIM_APPLIED', () => {
    const shortAudio: AudioSummary = { ...SAMPLE_AUDIO, duration: 0.1 }
    const applied = loopSessionReducer(INITIAL_LOOP_SESSION_STATE, {
      type: 'TRIM_APPLIED',
      audio: shortAudio,
    })
    expect(applied.start).toBe(0)
    expect(applied.end).toBe(0.1)
    expect(applied.crossfadeMs).toBe(
      Math.min(DEFAULT_CROSSFADE_MS, computeMaxCrossfadeMs(0, shortAudio.duration)),
    )
    expect(applied.curve).toBe('equalPower')
  })

  it('retains metricAnchor within vocal-risk tolerance and clears it past 40 ms', () => {
    const withCandidate = loopSessionReducer(
      loopSessionReducer(INITIAL_LOOP_SESSION_STATE, {
        type: 'TRIM_APPLIED',
        audio: SAMPLE_AUDIO,
      }),
      { type: 'CANDIDATE_APPLIED', candidate: SAMPLE_CANDIDATE },
    )
    expect(withCandidate.metricAnchor).not.toBeNull()

    const nudgedWithin = loopSessionReducer(withCandidate, {
      type: 'BOUNDS_CHANGED',
      start: 2.04,
      end: 9.96,
      crossfadeMs: 80,
    })
    expect(nudgedWithin.selectedCandidateId).toBeNull()
    expect(nudgedWithin.metricAnchor).toEqual(withCandidate.metricAnchor)

    const nudgedPast = loopSessionReducer(nudgedWithin, {
      type: 'BOUNDS_CHANGED',
      start: 2.041,
      end: 9.96,
      crossfadeMs: 80,
    })
    expect(nudgedPast.metricAnchor).toBeNull()
  })

  it('preserves analysisMode across PROJECT_CLEARED', () => {
    const vocalMode = loopSessionReducer(INITIAL_LOOP_SESSION_STATE, {
      type: 'ANALYSIS_MODE_CHANGED',
      mode: 'vocal',
    })
    const loaded = loopSessionReducer(vocalMode, {
      type: 'TRIM_APPLIED',
      audio: SAMPLE_AUDIO,
    })
    const cleared = loopSessionReducer(loaded, { type: 'PROJECT_CLEARED' })
    expect(cleared.audio).toBeNull()
    expect(cleared.analysisMode).toBe('vocal')
  })
})
