import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type {
  AnalysisProgressEvent,
  AnalysisResult,
  AudioSummary,
  LoopCandidate,
  PlaybackState,
  SeamPreviewData,
} from './api/types'
import { I18nProvider } from './lib/i18n'
import App from './App'

const backendMocks = vi.hoisted(() => {
  let fileDropHandlers: {
    onEnter?: () => void
    onLeave?: () => void
    onDrop: (paths: string[]) => void
  } | null = null
  let progressListener: ((event: AnalysisProgressEvent) => void) | null = null

  return {
    getFileDropHandlers: () => fileDropHandlers,
    getProgressListener: () => progressListener,
    resetListeners: () => {
      fileDropHandlers = null
      progressListener = null
    },
    isTauriRuntime: vi.fn(() => true),
    loadAudio: vi.fn(),
    applyTrim: vi.fn(),
    cancelTrim: vi.fn(() => Promise.resolve()),
    clearAudio: vi.fn(() => Promise.resolve()),
    analyzeLoops: vi.fn(),
    cancelAnalysis: vi.fn(() => Promise.resolve()),
    updateLoopParams: vi.fn(),
    previewSeamParams: vi.fn(),
    snapToZeroCrossing: vi.fn(),
    playLoop: vi.fn(),
    auditionSeam: vi.fn(),
    playTrimPreview: vi.fn(),
    pausePlayback: vi.fn(),
    seekPlayback: vi.fn(),
    getPlaybackState: vi.fn(),
    setPlaybackVolume: vi.fn((v: number) => Promise.resolve(v)),
    exportLoop: vi.fn(),
    pickAudioFile: vi.fn(),
    pickSaveWavPath: vi.fn(),
    onAnalysisProgress: vi.fn(async (cb: (event: AnalysisProgressEvent) => void) => {
      progressListener = cb
      return () => {
        if (progressListener === cb) progressListener = null
      }
    }),
    onFileDrop: vi.fn(
      async (handlers: {
        onEnter?: () => void
        onLeave?: () => void
        onDrop: (paths: string[]) => void
      }) => {
        fileDropHandlers = handlers
        return () => {
          if (fileDropHandlers === handlers) fileDropHandlers = null
        }
      },
    ),
    minimizeWindow: vi.fn(() => Promise.resolve()),
    toggleMaximizeWindow: vi.fn(() => Promise.resolve(false)),
    isWindowMaximized: vi.fn(() => Promise.resolve(false)),
    closeWindow: vi.fn(() => Promise.resolve()),
  }
})

vi.mock('./api/backend', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./api/backend')>()
  return {
    ...actual,
    isTauriRuntime: backendMocks.isTauriRuntime,
    loadAudio: backendMocks.loadAudio,
    applyTrim: backendMocks.applyTrim,
    cancelTrim: backendMocks.cancelTrim,
    clearAudio: backendMocks.clearAudio,
    analyzeLoops: backendMocks.analyzeLoops,
    cancelAnalysis: backendMocks.cancelAnalysis,
    updateLoopParams: backendMocks.updateLoopParams,
    previewSeamParams: backendMocks.previewSeamParams,
    snapToZeroCrossing: backendMocks.snapToZeroCrossing,
    playLoop: backendMocks.playLoop,
    auditionSeam: backendMocks.auditionSeam,
    playTrimPreview: backendMocks.playTrimPreview,
    pausePlayback: backendMocks.pausePlayback,
    seekPlayback: backendMocks.seekPlayback,
    getPlaybackState: backendMocks.getPlaybackState,
    setPlaybackVolume: backendMocks.setPlaybackVolume,
    exportLoop: backendMocks.exportLoop,
    pickAudioFile: backendMocks.pickAudioFile,
    pickSaveWavPath: backendMocks.pickSaveWavPath,
    onAnalysisProgress: backendMocks.onAnalysisProgress,
    onFileDrop: backendMocks.onFileDrop,
    minimizeWindow: backendMocks.minimizeWindow,
    toggleMaximizeWindow: backendMocks.toggleMaximizeWindow,
    isWindowMaximized: backendMocks.isWindowMaximized,
    closeWindow: backendMocks.closeWindow,
  }
})

const SAMPLE_AUDIO: AudioSummary = {
  fileName: 'vocal-hook.wav',
  filePath: 'C:/tracks/vocal-hook.wav',
  sampleRate: 48000,
  channels: 2,
  duration: 20,
  bitDepth: 24,
  formatLabel: 'WAV',
  peaks: [
    [-0.4, 0.4],
    [-0.6, 0.6],
  ],
}

const SAMPLE_PREVIEW: SeamPreviewData = {
  tail: [0, 0.25, 0],
  head: [0, 0.25, 0],
  blended: [0, 0.25, 0],
  crossfadeStartRatio: 0.25,
  crossfadeEndRatio: 0.75,
  phaseCorrelation: 0.93,
  seamContinuity: 0.9,
  loopDuration: 7.9,
}

const VOCAL_RISK_CANDIDATE: LoopCandidate = {
  id: 1,
  start: 2.0,
  end: 10.0,
  loopDuration: 8.0,
  confidence: 91,
  crossfadeMs: 120,
  curve: 'equalPower',
  bars: 4,
  diagnostics: {
    harmony: 0.92,
    recurrence: 0.9,
    rhythm: 0.94,
    phase: 0.95,
    timbre: 0.89,
  },
  seamMetrics: {
    subBassCorr: 0.91,
    energyJumpDb: 0.4,
    spectralDist: 0.1,
    vocalCutRisk: 0.36,
    beatJitterMs: 3.2,
    barPhaseErr: 0,
  },
  barPhase: 0,
}

const SAMPLE_ANALYSIS: AnalysisResult = {
  bpm: 120,
  beatsPerBar: 4,
  beatTimes: [0.5, 1.0, 1.5, 2.0, 2.5],
  candidates: [VOCAL_RISK_CANDIDATE],
  downbeatOffset: 0,
  regime: 'metered',
  meterConfidence: 0.92,
  bpmConfidence: 0.96,
  durationSec: 20,
  sampleRate: 48000,
}

const IDLE_PLAYBACK: PlaybackState = {
  playing: false,
  mode: 'idle',
  positionSec: 0,
  loopOffsetSec: 0,
  loopDurationSec: 0,
  audioAvailable: true,
  audioError: null,
}

function renderApp() {
  return render(
    <I18nProvider initialLocale="en">
      <App />
    </I18nProvider>,
  )
}

function mockElementRect(el: HTMLElement, width: number, height: number) {
  vi.spyOn(el, 'getBoundingClientRect').mockReturnValue({
    x: 0,
    y: 0,
    left: 0,
    top: 0,
    right: width,
    bottom: height,
    width,
    height,
    toJSON: () => ({}),
  } as DOMRect)
}

function stubPointerCapture(el: HTMLElement) {
  el.setPointerCapture = vi.fn()
  el.hasPointerCapture = vi.fn(() => true)
  el.releasePointerCapture = vi.fn()
}

beforeEach(() => {
  vi.clearAllMocks()
  backendMocks.resetListeners()
  backendMocks.isTauriRuntime.mockReturnValue(true)
  backendMocks.loadAudio.mockResolvedValue(SAMPLE_AUDIO)
  backendMocks.applyTrim.mockResolvedValue(SAMPLE_AUDIO)
  backendMocks.updateLoopParams.mockResolvedValue(SAMPLE_PREVIEW)
  backendMocks.previewSeamParams.mockResolvedValue(SAMPLE_PREVIEW)
  backendMocks.analyzeLoops.mockResolvedValue(SAMPLE_ANALYSIS)
  backendMocks.pausePlayback.mockResolvedValue(IDLE_PLAYBACK)
  backendMocks.getPlaybackState.mockResolvedValue(IDLE_PLAYBACK)
  backendMocks.snapToZeroCrossing.mockImplementation(async (t: number) => t + 0.002)
})

afterEach(() => {
  vi.useRealTimers()
  cleanup()
})

describe('App behavioral contracts (happy-dom)', () => {
  it('defaults manual loop curve to equalPower and preserves Cuts vocal across crossfade, curve, and <= 40 ms nudges before clearing past 40 ms', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))

    await screen.findByRole('region', { name: 'Seam inspector' })
    expect(backendMocks.updateLoopParams).toHaveBeenCalledWith(0, 20, 40, 'equalPower')

    fireEvent.click(screen.getByRole('button', { name: /Find seams/i }))
    const seamRegion = screen.getByRole('region', { name: 'Seam inspector' })
    expect(await within(seamRegion).findByText('Cuts vocal')).toBeTruthy()

    const crossfadeSlider = within(seamRegion).getByLabelText('Crossfade')
    fireEvent.change(crossfadeSlider, { target: { value: '240' } })
    expect(within(seamRegion).queryByText('Cuts vocal')).not.toBeNull()

    fireEvent.click(within(seamRegion).getByRole('button', { name: 'Linear' }))
    expect(within(seamRegion).queryByText('Cuts vocal')).not.toBeNull()

    fireEvent.click(within(seamRegion).getByRole('button', { name: 'Smooth' }))
    expect(within(seamRegion).queryByText('Cuts vocal')).not.toBeNull()

    fireEvent.click(within(seamRegion).getByRole('button', { name: /Fine-tune/i }))
    const startNudgeGroup = within(seamRegion).getByRole('group', { name: 'Fine-adjust start' })
    const endNudgeGroup = within(seamRegion).getByRole('group', { name: 'Fine-adjust end' })
    const plusTenStart = within(startNudgeGroup).getByRole('button', { name: '+10' })
    const plusOneStart = within(startNudgeGroup).getByRole('button', { name: '+1' })
    const minusTenEnd = within(endNudgeGroup).getByRole('button', { name: '-10' })

    for (let i = 0; i < 4; i += 1) {
      fireEvent.click(plusTenStart)
    }
    for (let i = 0; i < 3; i += 1) {
      fireEvent.click(minusTenEnd)
    }
    expect(within(seamRegion).queryByText('Cuts vocal')).not.toBeNull()

    fireEvent.click(plusOneStart)
    expect(within(seamRegion).queryByText('Cuts vocal')).toBeNull()
  })

  it('defers the full loop render until playback after preview-only boundary nudges', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    backendMocks.playLoop.mockResolvedValue({
      playing: true,
      mode: 'loop',
      positionSec: 0,
      loopOffsetSec: 0,
      loopDurationSec: 20,
      audioAvailable: true,
      audioError: null,
    })
    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    // The initial trim confirmation performed one full render.
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(1)

    const seamRegion = screen.getByRole('region', { name: 'Seam inspector' })
    fireEvent.click(within(seamRegion).getByRole('button', { name: /Fine-tune/i }))
    const startNudgeGroup = within(seamRegion).getByRole('group', { name: 'Fine-adjust start' })
    fireEvent.click(within(startNudgeGroup).getByRole('button', { name: '+10' }))

    // The debounced boundary sync stays preview-only (metrics, no render commit).
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 80))
    })
    expect(backendMocks.previewSeamParams).toHaveBeenCalledTimes(1)
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(1)

    // Playback must finish the stale render before starting.
    fireEvent.click(screen.getByRole('button', { name: /Play/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(2)
    expect(backendMocks.playLoop).toHaveBeenCalledTimes(1)
  })

  it('commits a new loop region when dragging across the waveform', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    const { container } = renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    const stage = container.querySelector('.waveform-stage') as HTMLDivElement
    expect(stage).not.toBeNull()
    mockElementRect(stage, 424, 240)
    stubPointerCapture(stage)

    // 424 px wide minus 24 px padding maps 400 px across 20 s (20 px/s):
    // x=52 → 2 s, x=312 → 15 s.
    fireEvent.pointerDown(stage, { button: 0, pointerId: 1, clientX: 52, clientY: 80 })
    fireEvent.pointerMove(stage, { pointerId: 1, clientX: 120, clientY: 80 })
    fireEvent.pointerMove(stage, { pointerId: 1, clientX: 312, clientY: 80 })
    fireEvent.pointerUp(stage, { pointerId: 1, clientX: 312, clientY: 80 })

    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })

    // The selection replaces the loop bounds and commits one full render for 2 s → 15 s.
    expect(backendMocks.updateLoopParams).toHaveBeenLastCalledWith(2, 15, 40, 'equalPower')
  })

  it('isolates Escape and Space when ConfirmDialog is stacked over TrimModal', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    let trimPlaying = false
    backendMocks.playTrimPreview.mockImplementation(async () => {
      trimPlaying = true
      return {
        playing: true,
        mode: 'trim',
        positionSec: 0,
        loopOffsetSec: 0,
        loopDurationSec: 20,
        audioAvailable: true,
        audioError: null,
      }
    })
    backendMocks.getPlaybackState.mockImplementation(async () => ({
      playing: trimPlaying,
      mode: trimPlaying ? 'trim' : 'idle',
      positionSec: 0,
      loopOffsetSec: 0,
      loopDurationSec: trimPlaying ? 20 : 0,
      audioAvailable: true,
      audioError: null,
    }))

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    await screen.findByRole('dialog', { name: 'Trim source file' })

    const dropHandlers = backendMocks.getFileDropHandlers()
    expect(dropHandlers).not.toBeNull()
    act(() => {
      dropHandlers?.onDrop(['C:/tracks/second-song.wav'])
    })

    const confirmDialog = await screen.findByRole('alertdialog', { name: 'Open a new file?' })
    expect(confirmDialog).toBeTruthy()
    expect(screen.queryByRole('dialog', { name: 'Trim source file' })).not.toBeNull()

    fireEvent.keyDown(window, { code: 'Space', key: ' ' })
    expect(backendMocks.playTrimPreview).not.toHaveBeenCalled()

    fireEvent.keyDown(window, { code: 'Escape', key: 'Escape' })
    expect(screen.queryByRole('alertdialog')).toBeNull()
    expect(screen.queryByRole('dialog', { name: 'Trim source file' })).not.toBeNull()
    expect(backendMocks.cancelTrim).not.toHaveBeenCalled()

    fireEvent.keyDown(window, { code: 'Space', key: ' ' })
    expect(backendMocks.playTrimPreview).toHaveBeenCalledTimes(1)

    const previewBtn = await screen.findByRole('button', { name: /Stop/i })
    expect(previewBtn.classList.contains('is-playing')).toBe(true)

    fireEvent.keyDown(window, { code: 'Escape', key: 'Escape' })
    await act(async () => {
      await Promise.resolve()
    })
    expect(backendMocks.cancelTrim).toHaveBeenCalledTimes(1)
    expect(screen.queryByRole('dialog', { name: 'Trim source file' })).toBeNull()
  })

  it('seeks playback while drag-scrubbing in TrimModal without snapping back from stale polls', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)

    let currentBackendPos = 1.0
    let resolveStalePoll: ((state: PlaybackState) => void) | null = null
    let interceptNextPoll = false

    backendMocks.playTrimPreview.mockImplementation(
      async (_start: number, _end: number, fromSec?: number | null) => {
        currentBackendPos = fromSec ?? 0
        return {
          playing: true,
          mode: 'trim',
          positionSec: currentBackendPos,
          loopOffsetSec: currentBackendPos,
          loopDurationSec: 20,
          audioAvailable: true,
          audioError: null,
        }
      },
    )

    backendMocks.seekPlayback.mockImplementation(async (positionSec: number) => {
      currentBackendPos = positionSec
      return {
        playing: true,
        mode: 'trim',
        positionSec: currentBackendPos,
        loopOffsetSec: currentBackendPos,
        loopDurationSec: 20,
        audioAvailable: true,
        audioError: null,
      }
    })

    backendMocks.pausePlayback.mockImplementation(async () => ({
      playing: false,
      mode: 'trim',
      positionSec: currentBackendPos,
      loopOffsetSec: currentBackendPos,
      loopDurationSec: 20,
      audioAvailable: true,
      audioError: null,
    }))

    backendMocks.getPlaybackState.mockImplementation(() => {
      if (interceptNextPoll) {
        interceptNextPoll = false
        return new Promise<PlaybackState>((resolve) => {
          resolveStalePoll = resolve
        })
      }
      return Promise.resolve({
        playing: true,
        mode: 'trim',
        positionSec: currentBackendPos,
        loopOffsetSec: currentBackendPos,
        loopDurationSec: 20,
        audioAvailable: true,
        audioError: null,
      })
    })

    const { container } = renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    const canvasWrap = container.querySelector('.trim-canvas-wrap') as HTMLDivElement
    expect(canvasWrap).not.toBeNull()

    // 424 px total width minus 24 px horizontal plot padding maps 400 px across 20 s (20 px/sec).
    mockElementRect(canvasWrap, 424, 170)
    window.dispatchEvent(new Event('resize'))
    stubPointerCapture(canvasWrap)

    interceptNextPoll = true
    fireEvent.click(within(trimDialog).getByRole('button', { name: /Preview/i }))
    await screen.findByRole('button', { name: /Stop/i })

    fireEvent.pointerDown(canvasWrap, { button: 0, pointerId: 1, clientX: 112, clientY: 80 })
    fireEvent.pointerMove(canvasWrap, { pointerId: 1, clientX: 212, clientY: 80 })
    fireEvent.pointerMove(canvasWrap, { pointerId: 1, clientX: 312, clientY: 80 })

    await act(async () => {
      resolveStalePoll?.({
        playing: true,
        mode: 'trim',
        positionSec: 1.0,
        loopOffsetSec: 1.0,
        loopDurationSec: 20,
        audioAvailable: true,
        audioError: null,
      })
      await Promise.resolve()
    })

    fireEvent.pointerUp(canvasWrap, { pointerId: 1, clientX: 312, clientY: 80 })
    await act(async () => {
      await Promise.resolve()
    })

    expect(backendMocks.seekPlayback).toHaveBeenCalled()
    expect(backendMocks.seekPlayback).toHaveBeenLastCalledWith(15)
    expect(canvasWrap.style.cursor).toBe('crosshair')

    fireEvent.click(within(trimDialog).getByRole('button', { name: /Stop/i }))
    await screen.findByRole('button', { name: /Preview/i })
    fireEvent.click(within(trimDialog).getByRole('button', { name: /Preview/i }))
    expect(backendMocks.playTrimPreview).toHaveBeenLastCalledWith(0, 20, 15)
  })

  it('cancels pending flashStatus timers when persistent status text is set', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    let resolveAnalysis: ((result: AnalysisResult) => void) | null = null
    backendMocks.analyzeLoops.mockImplementation(
      () =>
        new Promise<AnalysisResult>((resolve) => {
          resolveAnalysis = resolve
        }),
    )

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    vi.useFakeTimers()

    const seamRegion = screen.getByRole('region', { name: 'Seam inspector' })
    fireEvent.click(within(seamRegion).getByRole('button', { name: /Fine-tune/i }))
    fireEvent.click(
      within(seamRegion).getByRole('button', { name: 'Align start to zero crossing' }),
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect(screen.getByText('Snapped to zero crossing')).toBeTruthy()

    act(() => {
      vi.advanceTimersByTime(500)
    })
    fireEvent.click(screen.getByRole('button', { name: /Find seams/i }))

    expect(screen.getByText('Multi-threaded musical analysis…')).toBeTruthy()
    expect(screen.getByText('Preparing audio signal')).toBeTruthy()

    act(() => {
      vi.advanceTimersByTime(3500)
    })
    expect(screen.queryByText('Multi-threaded musical analysis…')).not.toBeNull()

    await act(async () => {
      resolveAnalysis?.(SAMPLE_ANALYSIS)
      await Promise.resolve()
    })
  })

  it('focuses Cancel on danger ConfirmDialog and traps Tab focus inside the modal', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    const clearTrigger = screen.getByRole('button', { name: 'Clear' })
    clearTrigger.focus()
    fireEvent.click(clearTrigger)

    const alertDialog = await screen.findByRole('alertdialog', { name: 'Clear current project?' })
    const closeBtn = within(alertDialog).getByRole('button', { name: 'Close' })
    const cancelBtn = within(alertDialog).getByRole('button', { name: 'Cancel' })
    const confirmClearBtn = within(alertDialog).getByRole('button', { name: 'Clear' })

    expect(document.activeElement).toBe(cancelBtn)

    confirmClearBtn.focus()
    fireEvent.keyDown(window, { key: 'Tab', code: 'Tab' })
    expect(document.activeElement).toBe(closeBtn)

    fireEvent.keyDown(window, { key: 'Tab', code: 'Tab', shiftKey: true })
    expect(document.activeElement).toBe(confirmClearBtn)

    fireEvent.click(cancelBtn)
    expect(screen.queryByRole('alertdialog')).toBeNull()
    expect(document.activeElement).toBe(clearTrigger)
  })

  it('flushes pending boundary/crossfade edits before export even within the 45 ms debounce window', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    backendMocks.pickSaveWavPath.mockResolvedValue('C:/tracks/out.wav')
    backendMocks.exportLoop.mockResolvedValue({
      files: ['C:/tracks/out.wav'],
      loopStartSample: 0,
      loopLengthSamples: 480000,
      sampleRate: 48000,
    })

    const callOrder: string[] = []
    backendMocks.updateLoopParams.mockImplementation(async () => {
      callOrder.push('updateLoopParams')
      return SAMPLE_PREVIEW
    })
    backendMocks.exportLoop.mockImplementation(async () => {
      callOrder.push('exportLoop')
      return {
        files: ['C:/tracks/out.wav'],
        loopStartSample: 0,
        loopLengthSamples: 480000,
        sampleRate: 48000,
      }
    })

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    callOrder.length = 0
    const seamRegion = screen.getByRole('region', { name: 'Seam inspector' })
    fireEvent.click(within(seamRegion).getByRole('button', { name: /Fine-tune/i }))
    const startNudgeGroup = within(seamRegion).getByRole('group', { name: 'Fine-adjust start' })
    fireEvent.click(within(startNudgeGroup).getByRole('button', { name: '+10' }))

    // Immediately trigger export before the 45 ms debounce timer fires.
    fireEvent.keyDown(window, { key: 's', code: 'KeyS', ctrlKey: true })
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })

    expect(callOrder).toEqual(['updateLoopParams', 'exportLoop'])
    expect(backendMocks.updateLoopParams).toHaveBeenLastCalledWith(0.01, 20, 40, 'equalPower')
  })

  it('commits live loop updates when nudging during playback or releasing the crossfade slider', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    const playingLoop: PlaybackState = {
      playing: true,
      mode: 'loop',
      positionSec: 0,
      loopOffsetSec: 0,
      loopDurationSec: 20,
      audioAvailable: true,
      audioError: null,
    }
    backendMocks.playLoop.mockResolvedValue(playingLoop)
    backendMocks.getPlaybackState.mockResolvedValue(playingLoop)
    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    fireEvent.click(screen.getByRole('button', { name: /Play/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(1)

    const seamRegion = screen.getByRole('region', { name: 'Seam inspector' })
    fireEvent.click(within(seamRegion).getByRole('button', { name: /Fine-tune/i }))
    const startNudgeGroup = within(seamRegion).getByRole('group', { name: 'Fine-adjust start' })
    fireEvent.click(within(startNudgeGroup).getByRole('button', { name: '+10' }))

    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 80))
    })
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(2)
    expect(backendMocks.updateLoopParams).toHaveBeenLastCalledWith(0.01, 20, 40, 'equalPower')

    // Dragging the crossfade slider previews during drag and commits on pointer-up.
    const slider = within(seamRegion).getByRole('slider')
    fireEvent.change(slider, { target: { value: '120' } })
    fireEvent.pointerUp(slider)
    await act(async () => {
      await Promise.resolve()
    })
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(3)
    expect(backendMocks.updateLoopParams).toHaveBeenLastCalledWith(0.01, 20, 120, 'equalPower')
  })

  it('toggles the shortcuts help dialog with the ? key and clamps/cancels waveform region drags', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    const { container } = renderApp()

    // ? opens the shortcuts dialog even before a file is loaded, and ? / Escape closes it.
    fireEvent.keyDown(window, { key: '?', code: 'Slash', shiftKey: true })
    expect(await screen.findByRole('dialog', { name: 'Keyboard shortcuts' })).toBeTruthy()
    fireEvent.keyDown(window, { key: '?', code: 'Slash', shiftKey: true })
    expect(screen.queryByRole('dialog', { name: 'Keyboard shortcuts' })).toBeNull()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    const stage = container.querySelector('.waveform-stage') as HTMLDivElement
    mockElementRect(stage, 424, 240)
    stubPointerCapture(stage)

    // Pointer-cancel mid-selection discards the band without committing a render.
    const callsBefore = backendMocks.updateLoopParams.mock.calls.length
    fireEvent.pointerDown(stage, { button: 0, pointerId: 2, clientX: 52, clientY: 80 })
    fireEvent.pointerMove(stage, { pointerId: 2, clientX: 252, clientY: 80 })
    fireEvent.pointerCancel(stage, { pointerId: 2, clientX: 252, clientY: 80 })
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(callsBefore)

    // Dragging beyond canvas edges clamps committed bounds to [0, duration] without seeking first.
    fireEvent.pointerDown(stage, { button: 0, pointerId: 3, clientX: -40, clientY: 80 })
    fireEvent.pointerMove(stage, { pointerId: 3, clientX: 500, clientY: 80 })
    fireEvent.pointerUp(stage, { pointerId: 3, clientX: 500, clientY: 80 })
    await act(async () => {
      await Promise.resolve()
    })
    expect(backendMocks.seekPlayback).not.toHaveBeenCalled()
    expect(backendMocks.updateLoopParams).toHaveBeenLastCalledWith(0, 20, 40, 'equalPower')
  })
})
