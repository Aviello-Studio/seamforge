import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type {
  AnalysisProgressEvent,
  AnalysisResult,
  AudioSummary,
  FullTrackLoopResult,
  LoopCandidate,
  MashupAnalysisResult,
  MashupPreviewData,
  PlaybackState,
  SeamPreviewData,
  TransitionAnalysisResult,
  TransitionPreviewData,
} from './api/types'
import { resetInteractionModalityForTests } from './lib/dom'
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
    loadSecondaryAudio: vi.fn(),
    clearSecondaryAudio: vi.fn(() => Promise.resolve()),
    analyzeFullTrackLoop: vi.fn(),
    updateFullLoopParams: vi.fn(),
    previewFullLoopParams: vi.fn(),
    analyzeTransition: vi.fn(),
    renderTransitionMix: vi.fn(),
    analyzeMashup: vi.fn(),
    renderMashupMix: vi.fn(),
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
    loadSecondaryAudio: backendMocks.loadSecondaryAudio,
    clearSecondaryAudio: backendMocks.clearSecondaryAudio,
    analyzeFullTrackLoop: backendMocks.analyzeFullTrackLoop,
    updateFullLoopParams: backendMocks.updateFullLoopParams,
    previewFullLoopParams: backendMocks.previewFullLoopParams,
    analyzeTransition: backendMocks.analyzeTransition,
    renderTransitionMix: backendMocks.renderTransitionMix,
    analyzeMashup: backendMocks.analyzeMashup,
    renderMashupMix: backendMocks.renderMashupMix,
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
  window.localStorage.clear()
  resetInteractionModalityForTests('keyboard')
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

    fireEvent.click(screen.getByRole('button', { name: /Find loops/i }))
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
      within(seamRegion).getByRole('button', { name: 'Align start to quiet point' }),
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect(screen.getByText('Aligned to quiet point')).toBeTruthy()

    act(() => {
      vi.advanceTimersByTime(500)
    })
    fireEvent.click(screen.getByRole('button', { name: /Find loops/i }))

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

  it('keeps seam render pending after a failed syncSeamNow so Play retries rendering before starting', async () => {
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
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(1)

    // Curve switch triggers syncSeamNow directly; fail once so the committed render stays stale.
    backendMocks.updateLoopParams.mockRejectedValueOnce(new Error('render failed'))
    const seamRegion = screen.getByRole('region', { name: 'Seam inspector' })
    fireEvent.click(within(seamRegion).getByRole('button', { name: 'Linear' }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(2)

    // Pressing Play must detect seamRenderPendingRef === true and re-sync before calling playLoop.
    fireEvent.click(screen.getByRole('button', { name: /Play/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.updateLoopParams).toHaveBeenCalledTimes(3)
    expect(backendMocks.updateLoopParams).toHaveBeenLastCalledWith(0, 20, 40, 'constantGain')
    expect(backendMocks.playLoop).toHaveBeenCalledTimes(1)
  })

  it('prevents concurrent Save dialogs during handleExport and clears writing status if seam sync fails to commit', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    let resolveSavePath: ((path: string | null) => void) | null = null
    backendMocks.pickSaveWavPath.mockImplementation(
      () =>
        new Promise<string | null>((resolve) => {
          resolveSavePath = resolve
        }),
    )
    backendMocks.exportLoop.mockResolvedValue({
      files: ['C:/tracks/out.wav'],
      loopStartSample: 0,
      loopLengthSamples: 480000,
      sampleRate: 48000,
    })

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    const exportBtn = screen.getByRole('button', { name: 'Export WAV' })
    fireEvent.click(exportBtn)
    fireEvent.click(exportBtn)
    fireEvent.keyDown(window, { key: 's', code: 'KeyS', ctrlKey: true })

    expect(backendMocks.pickSaveWavPath).toHaveBeenCalledTimes(1)

    await act(async () => {
      resolveSavePath?.('C:/tracks/out.wav')
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.exportLoop).toHaveBeenCalledTimes(1)

    // When a pending seam sync during export is superseded (syncSeamNow returns false without error),
    // the "Writing WAV..." status must not remain stuck on screen.
    let resolveExportSync: ((preview: SeamPreviewData) => void) | null = null
    backendMocks.pickSaveWavPath.mockResolvedValueOnce('C:/tracks/out-2.wav')
    const seamRegion = screen.getByRole('region', { name: 'Seam inspector' })
    fireEvent.click(within(seamRegion).getByRole('button', { name: /Fine-tune/i }))
    const startNudgeGroup = within(seamRegion).getByRole('group', { name: 'Fine-adjust start' })
    fireEvent.click(within(startNudgeGroup).getByRole('button', { name: '+10' }))

    backendMocks.updateLoopParams.mockImplementationOnce(
      () =>
        new Promise<SeamPreviewData>((resolve) => {
          resolveExportSync = resolve
        }),
    )

    fireEvent.click(exportBtn)
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    const transportRegion = screen.getByRole('contentinfo', { name: 'Transport and export' })
    expect(within(transportRegion).getByRole('status').textContent).toBe(
      'Writing WAV at native sample rate…',
    )

    // Supersede the in-flight export seam sync with a newer curve update before it resolves.
    backendMocks.updateLoopParams.mockResolvedValueOnce(SAMPLE_PREVIEW)
    fireEvent.click(within(seamRegion).getByRole('button', { name: 'Linear' }))
    await act(async () => {
      resolveExportSync?.(SAMPLE_PREVIEW)
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(within(transportRegion).queryByRole('status')).toBeNull()
    expect(backendMocks.exportLoop).toHaveBeenCalledTimes(1)
  })

  it('does not hijack Space on focused buttons or radios and pauses global shortcuts while Export popover is open', async () => {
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

    // Focused <button>: capture-phase Space must not hijack or preventDefault.
    const findSeamsBtn = screen.getByRole('button', { name: /Find loops/i })
    findSeamsBtn.focus()
    const btnSpace = new KeyboardEvent('keydown', {
      code: 'Space',
      key: ' ',
      bubbles: true,
      cancelable: true,
    })
    findSeamsBtn.dispatchEvent(btnSpace)
    expect(btnSpace.defaultPrevented).toBe(false)
    expect(backendMocks.playLoop).not.toHaveBeenCalled()

    // Open the TransportBar Export popover: focused radio Space is not hijacked AND global shortcuts pause.
    const exportSettingsBtn = screen.getByRole('button', { name: 'Export settings' })
    fireEvent.click(exportSettingsBtn)
    const loopOnlyRadio = screen.getByRole('radio', { name: /Loop only/i })
    loopOnlyRadio.focus()
    const radioSpace = new KeyboardEvent('keydown', {
      code: 'Space',
      key: ' ',
      bubbles: true,
      cancelable: true,
    })
    loopOnlyRadio.dispatchEvent(radioSpace)
    expect(radioSpace.defaultPrevented).toBe(false)
    expect(backendMocks.playLoop).not.toHaveBeenCalled()

    // Global shortcuts on window are disabled while the popover is open.
    fireEvent.keyDown(window, { code: 'Space', key: ' ' })
    fireEvent.keyDown(window, { code: 'KeyS', key: 's' })
    fireEvent.keyDown(window, { key: '?', code: 'Slash', shiftKey: true })
    expect(backendMocks.playLoop).not.toHaveBeenCalled()
    expect(backendMocks.auditionSeam).not.toHaveBeenCalled()
    expect(screen.queryByRole('dialog', { name: 'Keyboard shortcuts' })).toBeNull()

    // Closing the popover with Escape re-enables global shortcuts.
    fireEvent.keyDown(window, { key: 'Escape', code: 'Escape' })
    expect(screen.queryByRole('dialog', { name: 'Export options' })).toBeNull()

    fireEvent.keyDown(window, { code: 'Space', key: ' ' })
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.playLoop).toHaveBeenCalledTimes(1)
  })

  it('blocks concurrent confirm or duplicate cancel while handleCancelTrim is in flight', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    let resolveCancelTrim: (() => void) | null = null
    backendMocks.cancelTrim.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolveCancelTrim = resolve
        }),
    )

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })

    const closeBtn = within(trimDialog).getByRole('button', { name: 'Close trim dialog' })
    const useFullBtn = within(trimDialog).getByRole('button', { name: 'Use full file' })

    fireEvent.click(closeBtn)
    await act(async () => {
      await Promise.resolve()
    })
    // While cancelTrim is still in flight, both confirm and a second cancel must bail out.
    fireEvent.click(useFullBtn)
    fireEvent.click(closeBtn)
    expect(backendMocks.applyTrim).not.toHaveBeenCalled()
    expect(backendMocks.cancelTrim).toHaveBeenCalledTimes(1)

    await act(async () => {
      resolveCancelTrim?.()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(screen.queryByRole('dialog', { name: 'Trim source file' })).toBeNull()
    expect(backendMocks.applyTrim).not.toHaveBeenCalled()
  })

  it('clears isLoadingFile without setting an error when the current loadAudio rejects as cancelled', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    backendMocks.loadAudio.mockRejectedValueOnce({
      kind: 'cancelled',
      message: 'Cancelled',
    })

    renderApp()

    const chooseBtn = screen.getByRole('button', { name: /Choose file/i }) as HTMLButtonElement
    fireEvent.click(chooseBtn)
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })

    // Loading state must be cleared (button re-enabled) with no error banner shown.
    expect(chooseBtn.disabled).toBe(false)
    expect(screen.queryByRole('alert')).toBeNull()
    expect(screen.queryByText(/Cancelled/i)).toBeNull()

    // A subsequent file open works normally.
    fireEvent.click(chooseBtn)
    expect(await screen.findByRole('dialog', { name: 'Trim source file' })).toBeTruthy()
  })

  it('pauses playback state polling while document is hidden and resumes on visibilitychange', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    const playingState: PlaybackState = {
      playing: true,
      mode: 'loop',
      positionSec: 1.5,
      loopOffsetSec: 1.5,
      loopDurationSec: 20,
      audioAvailable: true,
      audioError: null,
    }
    backendMocks.playLoop.mockResolvedValue(playingState)
    backendMocks.getPlaybackState.mockResolvedValue(playingState)

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    vi.useFakeTimers()
    const hiddenGetter = vi.spyOn(document, 'hidden', 'get').mockReturnValue(false)

    try {
      fireEvent.click(screen.getByRole('button', { name: /Play/i }))
      await act(async () => {
        await Promise.resolve()
        await Promise.resolve()
        await Promise.resolve()
      })
      const callsWhileVisible = backendMocks.getPlaybackState.mock.calls.length
      expect(callsWhileVisible).toBeGreaterThanOrEqual(1)

      // Hide document: timers must stop firing while hidden.
      hiddenGetter.mockReturnValue(true)
      act(() => {
        document.dispatchEvent(new Event('visibilitychange'))
        vi.advanceTimersByTime(250)
      })
      expect(backendMocks.getPlaybackState).toHaveBeenCalledTimes(callsWhileVisible)

      // Restore visibility: polling resumes immediately.
      hiddenGetter.mockReturnValue(false)
      await act(async () => {
        document.dispatchEvent(new Event('visibilitychange'))
        await Promise.resolve()
        await Promise.resolve()
      })
      expect(backendMocks.getPlaybackState.mock.calls.length).toBeGreaterThan(callsWhileVisible)
    } finally {
      hiddenGetter.mockRestore()
    }
  })

  it('coalesces rapid volume slider drags to latest-wins while flushing the final gain', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    let resolveFirstVolume: ((v: number) => void) | null = null
    let callCount = 0
    backendMocks.setPlaybackVolume.mockImplementation((v: number) => {
      callCount += 1
      if (callCount === 1) {
        return new Promise<number>((resolve) => {
          resolveFirstVolume = resolve
        })
      }
      return Promise.resolve(v)
    })

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    const volumeSlider = screen.getByRole('slider', { name: 'Playback volume' })
    // Rapid continuous drag while the initial volume IPC is still in flight.
    fireEvent.change(volumeSlider, { target: { value: '0.6' } })
    fireEvent.change(volumeSlider, { target: { value: '0.45' } })
    fireEvent.change(volumeSlider, { target: { value: '0.3' } })
    fireEvent.change(volumeSlider, { target: { value: '0.15' } })

    expect(backendMocks.setPlaybackVolume).toHaveBeenCalledTimes(1)

    await act(async () => {
      resolveFirstVolume?.(0.85)
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })

    // Intermediate values (0.6, 0.45, 0.3) were coalesced; final 0.15 flushed cleanly.
    expect(backendMocks.setPlaybackVolume).toHaveBeenCalledTimes(2)
    expect(backendMocks.setPlaybackVolume).toHaveBeenLastCalledWith(0.15)
  })

  it('flushes unmute (A -> B -> A) when unmuting while mute IPC is still in flight', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    let resolveMute: ((v: number) => void) | null = null
    backendMocks.setPlaybackVolume.mockImplementation((v: number) => {
      if (v === 0) {
        return new Promise<number>((resolve) => {
          resolveMute = resolve
        })
      }
      return Promise.resolve(v)
    })

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    // Initial gain (0.85) has settled.
    expect(backendMocks.setPlaybackVolume).toHaveBeenCalledWith(0.85)

    // Toggle Mute (sends 0, held in flight), then immediately toggle Unmute (back to 0.85).
    fireEvent.click(screen.getByRole('button', { name: 'Mute' }))
    expect(backendMocks.setPlaybackVolume).toHaveBeenLastCalledWith(0)

    fireEvent.click(screen.getByRole('button', { name: 'Unmute' }))

    await act(async () => {
      resolveMute?.(0)
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })

    expect(backendMocks.setPlaybackVolume).toHaveBeenLastCalledWith(0.85)
  })

  it('plays trim preview on Space instead of loading when opening a second file, and does not hijack Space after pointer clicks', async () => {
    const SECOND_AUDIO: AudioSummary = {
      ...SAMPLE_AUDIO,
      fileName: 'second-track.wav',
      filePath: 'C:/tracks/second-track.wav',
    }
    backendMocks.pickAudioFile
      .mockResolvedValueOnce(SAMPLE_AUDIO.filePath)
      .mockResolvedValueOnce(SECOND_AUDIO.filePath)
    backendMocks.loadAudio
      .mockResolvedValueOnce(SAMPLE_AUDIO)
      .mockResolvedValueOnce(SECOND_AUDIO)
    backendMocks.playTrimPreview.mockResolvedValue({
      playing: true,
      mode: 'trim',
      positionSec: 0,
      loopOffsetSec: 0,
      loopDurationSec: 20,
      audioAvailable: true,
      audioError: null,
    })
    let loopPlaying = false
    backendMocks.playLoop.mockImplementation(async () => {
      loopPlaying = true
      return {
        playing: true,
        mode: 'loop',
        positionSec: 0,
        loopOffsetSec: 0,
        loopDurationSec: 20,
        audioAvailable: true,
        audioError: null,
      }
    })
    backendMocks.pausePlayback.mockImplementation(async () => {
      loopPlaying = false
      return IDLE_PLAYBACK
    })
    backendMocks.getPlaybackState.mockImplementation(async () => ({
      playing: loopPlaying,
      mode: loopPlaying ? 'loop' : 'idle',
      positionSec: 0,
      loopOffsetSec: 0,
      loopDurationSec: loopPlaying ? 20 : 0,
      audioAvailable: true,
      audioError: null,
    }))

    renderApp()

    // Load first file via pointer click.
    const chooseBtn = screen.getByRole('button', { name: /Choose file/i })
    fireEvent.pointerDown(chooseBtn)
    fireEvent.click(chooseBtn)
    const firstTrim = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.pointerDown(within(firstTrim).getByRole('button', { name: 'Use full file' }))
    fireEvent.click(within(firstTrim).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })
    expect(backendMocks.applyTrim).toHaveBeenCalledTimes(1)

    // Mouse-click the TitleBar Open button to load a second file (pointer modality).
    const openBtn = screen.getByRole('button', { name: 'Open' })
    fireEvent.pointerDown(openBtn)
    openBtn.focus()
    fireEvent.click(openBtn)

    const secondTrim = await screen.findByRole('dialog', { name: 'Trim source file' })
    // Focus lands on the dialog container, never the Apply button, so Space plays preview instead of loading.
    expect(document.activeElement).toBe(secondTrim)
    fireEvent.keyDown(document.activeElement as HTMLElement, { code: 'Space', key: ' ' })
    await act(async () => {
      await Promise.resolve()
    })
    expect(backendMocks.playTrimPreview).toHaveBeenCalledTimes(1)
    expect(backendMocks.applyTrim).toHaveBeenCalledTimes(1)

    // Shift+Tab from the TrimModal container wraps cleanly to the last focusable button (Apply trim).
    const applyBtn = within(secondTrim).getByRole('button', { name: 'Apply trim' })
    fireEvent.keyDown(secondTrim, { code: 'Tab', key: 'Tab', shiftKey: true })
    expect(document.activeElement).toBe(applyBtn)

    // Close TrimModal by confirming via pointer click, then verify Space plays loop even if Open/Find loops was clicked.
    fireEvent.pointerDown(applyBtn)
    fireEvent.click(applyBtn)
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.applyTrim).toHaveBeenCalledTimes(2)
    expect(document.activeElement).not.toBe(openBtn)

    // Click Find loops (leaves pointer focus on the button), then press Space -> toggles playback instead of re-clicking.
    const findLoopsBtn = screen.getByRole('button', { name: /Find loops/i })
    fireEvent.pointerDown(findLoopsBtn)
    findLoopsBtn.focus()
    const spaceAfterPointer = new KeyboardEvent('keydown', {
      code: 'Space',
      key: ' ',
      bubbles: true,
      cancelable: true,
    })
    findLoopsBtn.dispatchEvent(spaceAfterPointer)
    expect(spaceAfterPointer.defaultPrevented).toBe(true)
    await act(async () => {
      await Promise.resolve()
    })
    expect(backendMocks.playLoop).toHaveBeenCalledTimes(1)
    expect(document.activeElement).not.toBe(findLoopsBtn)

    // Pointer-clicking Zoom in and panning with ArrowRight must not re-enable Space button hijacking.
    const pauseCallsBefore = backendMocks.pausePlayback.mock.calls.length
    const zoomInBtn = screen.getByRole('button', { name: 'Zoom in' })
    fireEvent.pointerDown(zoomInBtn)
    zoomInBtn.focus()
    fireEvent.click(zoomInBtn)
    fireEvent.keyDown(zoomInBtn, { code: 'ArrowRight', key: 'ArrowRight' })
    const spaceAfterArrowPan = new KeyboardEvent('keydown', {
      code: 'Space',
      key: ' ',
      bubbles: true,
      cancelable: true,
    })
    zoomInBtn.dispatchEvent(spaceAfterArrowPan)
    expect(spaceAfterArrowPan.defaultPrevented).toBe(true)
    await act(async () => {
      await Promise.resolve()
    })
    expect(backendMocks.pausePlayback.mock.calls.length).toBe(pauseCallsBefore + 1)
    expect(document.activeElement).not.toBe(zoomInBtn)
  })

  it('supports keyboard zoom (+ / - / 0 / Ctrl++ / ISO / Z) and arrow panning on the waveform', async () => {
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    expect(screen.getByText('1.0×')).toBeTruthy()

    // Plain '=' / '+' zooms in to 1.5x.
    fireEvent.keyDown(window, { code: 'Equal', key: '+' })
    expect(screen.getByText('1.5×')).toBeTruthy()

    // Ctrl+'+' zooms in further and prevents browser page zoom.
    const ctrlZoom = new KeyboardEvent('keydown', {
      code: 'Equal',
      key: '+',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    })
    act(() => {
      window.dispatchEvent(ctrlZoom)
    })
    expect(ctrlZoom.defaultPrevented).toBe(true)
    expect(screen.getByText('2.3×')).toBeTruthy()

    // ArrowRight pans while zoomed without focusing the panbar.
    const panbar = screen.getByRole('scrollbar', { name: 'Waveform navigation' })
    const initialVal = Number(panbar.getAttribute('aria-valuenow'))
    fireEvent.keyDown(window, { code: 'ArrowRight', key: 'ArrowRight' })
    expect(Number(panbar.getAttribute('aria-valuenow'))).toBeGreaterThan(initialVal)

    // '-' zooms out, ISO '+' zooms in, ISO '-' zooms out, and '0' resets back to 1.0x.
    fireEvent.keyDown(window, { code: 'Minus', key: '-' })
    expect(screen.getByText('1.5×')).toBeTruthy()
    fireEvent.keyDown(window, { code: 'BracketRight', key: '+' })
    expect(screen.getByText('2.3×')).toBeTruthy()
    fireEvent.keyDown(window, { code: 'Slash', key: '-' })
    expect(screen.getByText('1.5×')).toBeTruthy()
    fireEvent.keyDown(window, { code: 'Digit0', key: '0' })
    expect(screen.getByText('1.0×')).toBeTruthy()

    // 'Z' zooms to seam.
    fireEvent.keyDown(window, { code: 'KeyZ', key: 'z' })
    expect(screen.queryByText('1.0×')).toBeNull()
  })

  it('switches Section -> Full track scope, calls analyzeFullTrackLoop + updateFullLoopParams, and updates strategy', async () => {
    const FULL_TRACK_RESULT: FullTrackLoopResult = {
      bpm: 120,
      beatsPerBar: 4,
      beatTimes: [0.5, 1.0, 1.5],
      downbeatOffset: 0,
      regime: 'metered',
      key: { tonic: 0, mode: 'major', label: 'C', camelot: '8B', confidence: 0.9 },
      durationSec: 20,
      sampleRate: 48000,
      activeStartSec: 0.1,
      activeEndSec: 19.8,
      candidates: [{ ...VOCAL_RISK_CANDIDATE, start: 0.1, end: 19.8, loopDuration: 19.7 }],
      recommendedMicroStretch: 1.004,
      recommendedTailMs: 320,
    }
    backendMocks.pickAudioFile.mockResolvedValue(SAMPLE_AUDIO.filePath)
    backendMocks.analyzeFullTrackLoop.mockResolvedValue(FULL_TRACK_RESULT)
    backendMocks.updateFullLoopParams.mockResolvedValue(SAMPLE_PREVIEW)

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    fireEvent.click(screen.getByRole('button', { name: 'Full track' }))
    await act(async () => {
      await Promise.resolve()
    })
    expect(backendMocks.updateFullLoopParams).toHaveBeenCalledTimes(1)

    fireEvent.click(screen.getByRole('button', { name: /Analyze full track/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.analyzeFullTrackLoop).toHaveBeenCalledWith({
      strategy: 'edgeWrap',
      mode: 'auto',
      tailMs: 250,
      enableMicroStretch: true,
    })
    expect(backendMocks.updateFullLoopParams).toHaveBeenLastCalledWith(
      expect.objectContaining({
        strategy: 'edgeWrap',
        startSec: 0.1,
        endSec: 19.8,
        tailMs: 320,
        microStretchRatio: 1.004,
      }),
    )

    fireEvent.click(screen.getByRole('button', { name: 'Reverb tail' }))
    await act(async () => {
      await Promise.resolve()
    })
    expect(backendMocks.updateFullLoopParams).toHaveBeenLastCalledWith(
      expect.objectContaining({
        strategy: 'tailFoldback',
      }),
    )
  })

  it('switches Loop -> Transition -> Mashup, loads Track B, renders mixes, auditions transition [S], and returns to Loop', async () => {
    const TRACK_B: AudioSummary = {
      ...SAMPLE_AUDIO,
      fileName: 'track-b.wav',
      filePath: 'C:/tracks/track-b.wav',
      duration: 28,
    }
    const TRANSITION_RES: TransitionAnalysisResult = {
      bpmA: 124,
      bpmB: 126,
      keyA: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
      keyB: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
      camelotDistance: 0,
      recommendedPitchShiftB: 0,
      durationASec: 20,
      durationBSec: 28,
      beatTimesA: [0.5, 1.0],
      beatTimesB: [0.5, 1.0],
      candidates: [
        {
          id: 1,
          exitASec: 16.0,
          entryBSec: 2.0,
          overlapSec: 6.0,
          overlapBars: 8,
          style: 'eqBassSwap',
          targetBpm: 125,
          speedRatioB: 0.99,
          pitchShiftB: 0,
          confidence: 92,
          harmonicCompatibility: 0.98,
          camelotDistance: 0,
          vocalClashRisk: 0.1,
          tempoMatchScore: 0.95,
        },
      ],
    }
    const TRANSITION_PREV: TransitionPreviewData = {
      curveALow: [1, 0.5, 0],
      curveBLow: [0, 0.5, 1],
      curveAMidHigh: [1, 0.6, 0],
      curveBMidHigh: [0, 0.4, 1],
      transitionStartSec: 10.0,
      transitionEndSec: 16.0,
      totalDurationSec: 42.0,
      loudnessGainBDb: -0.5,
    }
    const MASHUP_RES: MashupAnalysisResult = {
      bpmA: 124,
      bpmB: 126,
      keyA: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
      keyB: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
      camelotDistance: 0,
      durationASec: 20,
      durationBSec: 28,
      candidates: [
        {
          id: 1,
          role: 'aBeatBVocal',
          targetBpm: 125,
          speedRatioA: 1.0,
          speedRatioB: 0.99,
          pitchShiftA: 0,
          pitchShiftB: 0,
          offsetBSec: 0,
          offsetBarsB: 0,
          mashability: 90,
          harmonicScore: 0.96,
          rhythmScore: 0.94,
          spectralBalance: 0.89,
          vocalClashRisk: 0.12,
        },
      ],
    }
    const MASHUP_PREV: MashupPreviewData = {
      energyA: [0.6, 0.7],
      energyB: [0.5, 0.6],
      duckingCurve: [0.9, 0.7],
      totalDurationSec: 20.0,
      effectiveBpm: 125.0,
      loudnessGainADb: 0,
      loudnessGainBDb: -0.4,
    }

    backendMocks.pickAudioFile
      .mockResolvedValueOnce(SAMPLE_AUDIO.filePath)
      .mockResolvedValueOnce(TRACK_B.filePath)
    backendMocks.loadSecondaryAudio.mockResolvedValue(TRACK_B)
    backendMocks.analyzeTransition.mockResolvedValue(TRANSITION_RES)
    backendMocks.renderTransitionMix.mockResolvedValue(TRANSITION_PREV)
    backendMocks.analyzeMashup.mockResolvedValue(MASHUP_RES)
    backendMocks.renderMashupMix.mockResolvedValue(MASHUP_PREV)
    backendMocks.playLoop.mockResolvedValue({
      playing: true,
      mode: 'loop',
      positionSec: 7.5,
      loopOffsetSec: 7.5,
      loopDurationSec: 42.0,
      audioAvailable: true,
      audioError: null,
    })

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    // Switch to Transition mode and load Track B
    fireEvent.click(screen.getByRole('button', { name: 'Transition' }))
    await act(async () => {
      await Promise.resolve()
    })
    fireEvent.click(screen.getByRole('button', { name: /Open Track B/i }))
    await screen.findByText('track-b.wav')
    expect(backendMocks.loadSecondaryAudio).toHaveBeenCalledWith(TRACK_B.filePath)

    // Analyze & render Transition
    fireEvent.click(screen.getByRole('button', { name: /Find transitions/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.analyzeTransition).toHaveBeenCalledTimes(1)
    expect(backendMocks.renderTransitionMix).toHaveBeenCalledTimes(1)

    // Clicking Test transition [S] seeks & plays from max(0, transitionStartSec - 2.5) = 7.5 s
    fireEvent.click(screen.getByRole('button', { name: /Test transition/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.playLoop).toHaveBeenLastCalledWith(7.5)

    // Switch to Mashup mode, analyze & render Mashup, and change bass source
    fireEvent.click(screen.getByRole('button', { name: 'Mashup' }))
    await act(async () => {
      await Promise.resolve()
    })
    fireEvent.click(screen.getByRole('button', { name: /Analyze mashup/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.analyzeMashup).toHaveBeenCalledTimes(1)
    expect(backendMocks.renderMashupMix).toHaveBeenCalledTimes(1)

    const bassGroup = screen.getByRole('group', { name: 'Bass track source' })
    fireEvent.click(within(bassGroup).getByRole('button', { name: 'A' }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.renderMashupMix).toHaveBeenLastCalledWith(
      expect.objectContaining({ bassSource: 'trackA' }),
    )

    // Switching back to Loop re-syncs the loop render buffer cleanly
    const loopCallsBefore = backendMocks.updateLoopParams.mock.calls.length
    fireEvent.click(screen.getByRole('button', { name: 'Loop' }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.updateLoopParams.mock.calls.length).toBe(loopCallsBefore + 1)
  })

  it('flushes Mashup 90 ms debounce without aborting playLoop, avoids duplicate pointerUp+blur renders, cancels debounce on mode switch, re-renders Loop after Track B load, and supports intermediate Target BPM typing', async () => {
    const TRACK_B: AudioSummary = {
      ...SAMPLE_AUDIO,
      fileName: 'track-b.wav',
      filePath: 'C:/tracks/track-b.wav',
      duration: 28,
    }
    const MASHUP_RES: MashupAnalysisResult = {
      bpmA: 124,
      bpmB: 126,
      keyA: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
      keyB: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
      camelotDistance: 0,
      durationASec: 20,
      durationBSec: 28,
      candidates: [
        {
          id: 1,
          role: 'aBeatBVocal',
          targetBpm: 125,
          speedRatioA: 1.0,
          speedRatioB: 0.99,
          pitchShiftA: 0,
          pitchShiftB: 0,
          offsetBSec: 0,
          offsetBarsB: 0,
          mashability: 90,
          harmonicScore: 0.96,
          rhythmScore: 0.94,
          spectralBalance: 0.89,
          vocalClashRisk: 0.12,
        },
      ],
    }
    const MASHUP_PREV: MashupPreviewData = {
      energyA: [0.6, 0.7],
      energyB: [0.5, 0.6],
      duckingCurve: [0.9, 0.7],
      totalDurationSec: 20.0,
      effectiveBpm: 125.0,
      loudnessGainADb: 0,
      loudnessGainBDb: -0.4,
    }

    backendMocks.pickAudioFile
      .mockResolvedValueOnce(SAMPLE_AUDIO.filePath)
      .mockResolvedValueOnce(TRACK_B.filePath)
    backendMocks.loadSecondaryAudio.mockResolvedValue(TRACK_B)
    backendMocks.analyzeMashup.mockResolvedValue(MASHUP_RES)
    backendMocks.renderMashupMix.mockResolvedValue(MASHUP_PREV)
    backendMocks.playLoop.mockResolvedValue({
      playing: true,
      mode: 'loop',
      positionSec: 0,
      loopOffsetSec: 0,
      loopDurationSec: 20.0,
      audioAvailable: true,
      audioError: null,
    })

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    // (b) Load Track B in Transition mode (no transition rendered yet), then return to Loop -> MUST re-render loop!
    fireEvent.click(screen.getByRole('button', { name: 'Transition' }))
    await act(async () => {
      await Promise.resolve()
    })
    fireEvent.click(screen.getByRole('button', { name: /Open Track B/i }))
    await screen.findByText('track-b.wav')

    const loopCallsBeforeReturn = backendMocks.updateLoopParams.mock.calls.length
    fireEvent.click(screen.getByRole('button', { name: 'Loop' }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.updateLoopParams.mock.calls.length).toBe(loopCallsBeforeReturn + 1)

    // Switch to Mashup and run analysis
    fireEvent.click(screen.getByRole('button', { name: 'Mashup' }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    fireEvent.click(screen.getByRole('button', { name: /Analyze mashup/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.renderMashupMix).toHaveBeenCalledTimes(1)

    // (d) Intermediate digits in Target BPM input ("1" -> "13" -> "135") work cleanly
    const bpmInput = screen.getByRole('spinbutton', {
      name: 'Target mashup tempo in BPM',
    }) as HTMLInputElement
    fireEvent.focus(bpmInput)
    fireEvent.change(bpmInput, { target: { value: '1' } })
    expect(bpmInput.value).toBe('1')
    fireEvent.change(bpmInput, { target: { value: '13' } })
    expect(bpmInput.value).toBe('13')
    fireEvent.change(bpmInput, { target: { value: '135' } })
    expect(bpmInput.value).toBe('135')
    fireEvent.keyDown(bpmInput, { key: 'Enter', code: 'Enter' })
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.renderMashupMix).toHaveBeenLastCalledWith(
      expect.objectContaining({ targetBpm: 135 }),
    )

    // Pointer-up then blur on ducking slider commits ONCE (no duplicate render)
    const rendersBeforeSlider = backendMocks.renderMashupMix.mock.calls.length
    const duckingSlider = screen.getByRole('slider', { name: 'Automatic vocal ducking amount' })
    fireEvent.change(duckingSlider, { target: { value: '7' } })
    fireEvent.pointerUp(duckingSlider)
    fireEvent.blur(duckingSlider)
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.renderMashupMix).toHaveBeenCalledTimes(rendersBeforeSlider + 1)

    // (a) Play pressed within 90 ms Mashup debounce flushes render AND starts playLoop (playSeq stays valid)
    const rendersBeforePlay = backendMocks.renderMashupMix.mock.calls.length
    fireEvent.change(duckingSlider, { target: { value: '9' } })
    fireEvent.click(screen.getByRole('button', { name: /Play/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(backendMocks.renderMashupMix).toHaveBeenCalledTimes(rendersBeforePlay + 1)
    expect(backendMocks.renderMashupMix).toHaveBeenLastCalledWith(
      expect.objectContaining({ duckingDb: 9 }),
    )
    expect(backendMocks.playLoop).toHaveBeenCalledTimes(1)

    // (c) Switching mode cancels armed Mashup 220 ms debounce timer (no stray render fires)
    vi.useFakeTimers()
    const rendersBeforeSwitch = backendMocks.renderMashupMix.mock.calls.length
    fireEvent.change(duckingSlider, { target: { value: '11' } })
    fireEvent.click(screen.getByRole('button', { name: 'Loop' }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      vi.advanceTimersByTime(300)
      await Promise.resolve()
    })
    expect(backendMocks.renderMashupMix).toHaveBeenCalledTimes(rendersBeforeSwitch)
  })

  it('exports Transition and Mashup mixes as raw loopOnly WAV with -transition/-mashup filenames even when taggedWav is selected', async () => {
    const TRACK_B: AudioSummary = {
      ...SAMPLE_AUDIO,
      fileName: 'track-b.wav',
      filePath: 'C:/tracks/track-b.wav',
      duration: 28,
    }
    const TRANSITION_RES: TransitionAnalysisResult = {
      bpmA: 124,
      bpmB: 124,
      keyA: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
      keyB: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
      camelotDistance: 0,
      recommendedPitchShiftB: 0,
      durationASec: 20,
      durationBSec: 28,
      beatTimesA: [0.5],
      beatTimesB: [0.5],
      candidates: [
        {
          id: 1,
          exitASec: 16,
          entryBSec: 2,
          overlapSec: 6,
          overlapBars: 8,
          style: 'eqBassSwap',
          targetBpm: 124,
          speedRatioB: 1.0,
          pitchShiftB: 0,
          confidence: 92,
          harmonicCompatibility: 1.0,
          camelotDistance: 0,
          vocalClashRisk: 0.1,
          tempoMatchScore: 1.0,
        },
      ],
    }
    const TRANSITION_PREV: TransitionPreviewData = {
      curveALow: [1, 0],
      curveBLow: [0, 1],
      curveAMidHigh: [1, 0],
      curveBMidHigh: [0, 1],
      transitionStartSec: 10,
      transitionEndSec: 16,
      totalDurationSec: 42,
      loudnessGainBDb: 0,
    }
    backendMocks.pickAudioFile
      .mockResolvedValueOnce(SAMPLE_AUDIO.filePath)
      .mockResolvedValueOnce(TRACK_B.filePath)
    backendMocks.loadSecondaryAudio.mockResolvedValue(TRACK_B)
    backendMocks.analyzeTransition.mockResolvedValue(TRANSITION_RES)
    backendMocks.renderTransitionMix.mockResolvedValue(TRANSITION_PREV)
    backendMocks.pickSaveWavPath.mockResolvedValue('C:/tracks/vocal-hook-transition.wav')
    backendMocks.exportLoop.mockResolvedValue({
      files: ['C:/tracks/vocal-hook-transition.wav'],
      loopStartSample: 0,
      loopLengthSamples: 48000,
      sampleRate: 48000,
    })

    renderApp()

    fireEvent.click(screen.getByRole('button', { name: /Choose file/i }))
    const trimDialog = await screen.findByRole('dialog', { name: 'Trim source file' })
    fireEvent.click(within(trimDialog).getByRole('button', { name: 'Use full file' }))
    await screen.findByRole('region', { name: 'Seam inspector' })

    // Select taggedWav in export settings while in Loop mode
    fireEvent.click(screen.getByRole('button', { name: 'Export settings' }))
    fireEvent.click(screen.getByRole('radio', { name: /Intro \+ Loop \(1 tagged file\)/i }))
    fireEvent.keyDown(window, { key: 'Escape', code: 'Escape' })

    // Switch to Transition, load Track B, analyze & render, then export
    fireEvent.click(screen.getByRole('button', { name: 'Transition' }))
    await act(async () => {
      await Promise.resolve()
    })
    fireEvent.click(screen.getByRole('button', { name: /Open Track B/i }))
    await screen.findByText('track-b.wav')
    fireEvent.click(screen.getByRole('button', { name: /Find transitions/i }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })

    fireEvent.click(screen.getByRole('button', { name: 'Export WAV' }))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })

    expect(backendMocks.pickSaveWavPath).toHaveBeenCalledWith(
      'vocal-hook-transition.wav',
      expect.any(Object),
    )
    expect(backendMocks.exportLoop).toHaveBeenCalledWith(
      'C:/tracks/vocal-hook-transition.wav',
      'pcm24',
      'loopOnly',
    )
  })
})
