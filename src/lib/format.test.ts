import { describe, expect, it } from 'vitest'
import {
  clamp,
  defaultExportFileName,
  formatTime,
  formatTimeDetailed,
} from './format'

describe('clamp', () => {
  it('clamps values within bounds', () => {
    expect(clamp(5, 0, 10)).toBe(5)
    expect(clamp(-3, 0, 10)).toBe(0)
    expect(clamp(15, 0, 10)).toBe(10)
  })

  it('handles NaN and infinities safely', () => {
    expect(clamp(Number.NaN, 2, 8)).toBe(2)
    expect(clamp(Number.POSITIVE_INFINITY, 2, 8)).toBe(8)
    expect(clamp(Number.NEGATIVE_INFINITY, 2, 8)).toBe(2)
  })
})

describe('formatTime', () => {
  it('formats zero, negative, and non-finite inputs safely', () => {
    expect(formatTime(0)).toBe('0:00.00')
    expect(formatTime(-4.25)).toBe('0:00.00')
    expect(formatTime(Number.NaN)).toBe('0:00.00')
    expect(formatTime(Number.POSITIVE_INFINITY)).toBe('0:00.00')
  })

  it('formats sub-second, multi-second, and minute durations', () => {
    expect(formatTime(0.05)).toBe('0:00.05')
    expect(formatTime(0.5)).toBe('0:00.50')
    expect(formatTime(9.124)).toBe('0:09.12')
    expect(formatTime(59.999)).toBe('1:00.00')
    expect(formatTime(125.4)).toBe('2:05.40')
  })
})

describe('formatTimeDetailed', () => {
  it('formats zero, negative, and NaN inputs safely', () => {
    expect(formatTimeDetailed(0)).toBe('0:00.000')
    expect(formatTimeDetailed(-1)).toBe('0:00.000')
    expect(formatTimeDetailed(Number.NaN)).toBe('0:00.000')
  })

  it('formats millisecond precision and minute rollover', () => {
    expect(formatTimeDetailed(0.007)).toBe('0:00.007')
    expect(formatTimeDetailed(12.3456)).toBe('0:12.346')
    expect(formatTimeDetailed(59.9996)).toBe('1:00.000')
    expect(formatTimeDetailed(183.042)).toBe('3:03.042')
  })
})

describe('defaultExportFileName', () => {
  it('strips single or last extension and appends -seamless.wav', () => {
    expect(defaultExportFileName('ambient-pad.flac')).toBe('ambient-pad-seamless.wav')
    expect(defaultExportFileName('track.v2.final.mp3')).toBe('track.v2.final-seamless.wav')
  })

  it('handles files without extension, leading dot, and empty strings', () => {
    expect(defaultExportFileName('master_loop')).toBe('master_loop-seamless.wav')
    expect(defaultExportFileName('.hidden')).toBe('.hidden-seamless.wav')
    expect(defaultExportFileName('   ')).toBe('loop-seamless.wav')
  })

  it('appends -transition.wav and -mashup.wav when exporting mix modes', () => {
    expect(defaultExportFileName('track-a.wav', 'transition')).toBe('track-a-transition.wav')
    expect(defaultExportFileName('track-a.mp3', 'mashup')).toBe('track-a-mashup.wav')
    expect(defaultExportFileName('   ', 'transition')).toBe('mix-transition.wav')
    expect(defaultExportFileName('   ', 'mashup')).toBe('mix-mashup.wav')
  })
})
