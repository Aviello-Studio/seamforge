import { describe, expect, it } from 'vitest'
import { parseBackendError } from './backend'
import type { BackendErrorKind } from './types'

describe('parseBackendError', () => {
  it('parses structured Tauri BackendError payloads for every known kind', () => {
    expect(parseBackendError({ kind: 'cancelled', message: 'Analysis cancelled' })).toEqual({
      kind: 'cancelled',
      message: 'Analysis cancelled',
    })
    expect(parseBackendError({ kind: 'decode', message: 'Bad header' })).toEqual({
      kind: 'decode',
      message: 'Bad header',
    })

    const allKinds: BackendErrorKind[] = [
      'io',
      'decode',
      'dsp',
      'noAudioLoaded',
      'noLoopRendered',
      'invalidParams',
      'audioDevice',
      'cancelled',
      'internal',
    ]
    for (const kind of allKinds) {
      expect(parseBackendError({ kind, message: `failed: ${kind}` })).toEqual({
        kind,
        message: `failed: ${kind}`,
      })
    }
  })

  it('falls back cleanly for Error instances, strings, and untyped objects without [object Object]', () => {
    expect(parseBackendError(new Error('Disk full'))).toEqual({
      kind: null,
      message: 'Disk full',
    })
    expect(parseBackendError('Permission denied')).toEqual({
      kind: null,
      message: 'Permission denied',
    })
    expect(parseBackendError({ kind: 'unrecognized', message: 'Unexpected payload' })).toEqual({
      kind: null,
      message: 'Unexpected payload',
    })
    expect(parseBackendError({ code: 500 })).toEqual({
      kind: null,
      message: '{"code":500}',
    })
    expect(parseBackendError({})).toEqual({
      kind: null,
      message: 'Unknown error',
    })
    expect(parseBackendError(null)).toEqual({
      kind: null,
      message: '',
    })
    expect(parseBackendError(undefined)).toEqual({
      kind: null,
      message: '',
    })
  })
})
