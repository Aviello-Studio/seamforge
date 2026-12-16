import { describe, expect, it, vi } from 'vitest'
import { type Canvas2dContext, drawPeakBars } from './canvas'
import { drawSeamScope } from './seamScopeDraw'
import { drawWaveformOverlay } from './waveformDraw'

function createMockContext() {
  const fillStyles: unknown[] = []
  let currentFillStyle: string | CanvasGradient | CanvasPattern = ''
  const rectCalls: [number, number, number, number][] = []
  const strokeSpy = vi.fn()
  const fillSpy = vi.fn(() => {
    fillStyles.push(currentFillStyle)
  })
  const beginPathSpy = vi.fn()
  const fillRectSpy = vi.fn()

  const gradientStub: CanvasGradient = {
    addColorStop: vi.fn(),
  }

  const metricsStub: TextMetrics = {
    width: 40,
    actualBoundingBoxAscent: 0,
    actualBoundingBoxDescent: 0,
    actualBoundingBoxLeft: 0,
    actualBoundingBoxRight: 0,
    alphabeticBaseline: 0,
    emHeightAscent: 0,
    emHeightDescent: 0,
    fontBoundingBoxAscent: 0,
    fontBoundingBoxDescent: 0,
    hangingBaseline: 0,
    ideographicBaseline: 0,
  }

  const ctx: Canvas2dContext = {
    beginPath: beginPathSpy,
    closePath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    rect: vi.fn((x: number, y: number, w: number, h: number) => {
      rectCalls.push([x, y, w, h])
    }),
    roundRect: vi.fn(),
    clip: vi.fn(),
    fill: fillSpy,
    stroke: strokeSpy,
    fillRect: fillRectSpy,
    clearRect: vi.fn(),
    save: vi.fn(),
    restore: vi.fn(),
    setLineDash: vi.fn(),
    fillText: vi.fn(),
    measureText: vi.fn(() => metricsStub),
    createLinearGradient: vi.fn(() => gradientStub),
    strokeStyle: '',
    lineWidth: 1,
    lineJoin: 'miter',
    lineCap: 'butt',
    font: '',
    textAlign: 'left',
    textBaseline: 'alphabetic',
    get fillStyle() {
      return currentFillStyle
    },
    set fillStyle(val: string | CanvasGradient | CanvasPattern) {
      currentFillStyle = val
    },
  }

  return {
    ctx,
    beginPathSpy,
    fillSpy,
    fillRectSpy,
    strokeSpy,
    fillStyles,
    rectCalls,
  }
}

describe('canvas draw batching and shadow-free rendering', () => {
  it('batches drawPeakBars into at most two beginPath/fill passes without per-bar fillRect', () => {
    const { ctx, beginPathSpy, fillSpy, fillRectSpy, fillStyles, rectCalls } = createMockContext()
    const peaks: [number, number][] = Array.from({ length: 200 }, (_, i) => [
      -((i % 10) + 1) / 10,
      ((i % 10) + 1) / 10,
    ])

    drawPeakBars(ctx, {
      peaks,
      plotLeft: 12,
      plotWidth: 100,
      midY: 80,
      halfH: 50,
      totalDuration: 10,
      viewStart: 0,
      viewDuration: 10,
      activeStart: 2,
      activeEnd: 7,
      activeFill: '#active',
      inactiveFill: '#inactive',
    })

    expect(fillRectSpy).not.toHaveBeenCalled()
    expect(beginPathSpy).toHaveBeenCalledTimes(2)
    expect(fillSpy).toHaveBeenCalledTimes(2)
    expect(fillStyles).toEqual(['#inactive', '#active'])
    expect(rectCalls).toHaveLength(100)
  })

  it('uses a single pass when the entire viewport is active', () => {
    const { ctx, beginPathSpy, fillSpy, fillStyles, rectCalls } = createMockContext()
    drawPeakBars(ctx, {
      peaks: [
        [-0.5, 0.5],
        [-0.3, 0.3],
      ],
      plotLeft: 0,
      plotWidth: 40,
      midY: 50,
      halfH: 30,
      totalDuration: 4,
      viewStart: 1,
      viewDuration: 2,
      activeStart: 0,
      activeEnd: 4,
      activeFill: '#active',
      inactiveFill: '#inactive',
    })

    expect(beginPathSpy).toHaveBeenCalledTimes(1)
    expect(fillSpy).toHaveBeenCalledTimes(1)
    expect(fillStyles).toEqual(['#active'])
    expect(rectCalls).toHaveLength(40)
  })

  it('draws waveform playhead and seam scope blended polyline via double-stroke without shadowBlur', () => {
    const overlay = createMockContext()
    drawWaveformOverlay(overlay.ctx, {
      width: 400,
      height: 160,
      viewStart: 0,
      viewDuration: 10,
      selectBand: null,
      playheadSec: 5,
      timeToX: (sec) => 12 + (sec / 10) * 376,
    })
    expect(overlay.strokeSpy).toHaveBeenCalledTimes(2)
    expect(overlay.fillSpy).toHaveBeenCalledTimes(2)

    const scope = createMockContext()
    drawSeamScope(scope.ctx, {
      width: 320,
      height: 120,
      preview: {
        tail: [0, 0.4, -0.3, 0.2],
        head: [0, 0.3, -0.2, 0.1],
        blended: [0, 0.35, -0.25, 0.15],
        crossfadeStartRatio: 0.25,
        crossfadeEndRatio: 0.75,
        phaseCorrelation: 0.92,
        seamContinuity: 0.9,
        loopDuration: 8,
      },
      clampedCrossfade: 40,
      curve: 'equalPower',
      crossfadeLabel: 'Crossfade',
      unitMs: 'ms',
      legendTail: 'End',
      legendHead: 'Start',
    })
    expect(scope.strokeSpy.mock.calls.length).toBeGreaterThanOrEqual(4)
  })
})
