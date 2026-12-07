import type React from 'react'
import { useEffect, useRef, useState } from 'react'
import { AlertTriangle, ChevronDown, Magnet, SlidersHorizontal } from 'lucide-react'
import type { AnalysisRegime, CrossfadeCurve, SeamMetrics, SeamPreviewData } from '../api/types'
import { computeMaxCrossfadeMs } from '../lib/analysis'
import { drawRoundedRect, prepareCanvas2d } from '../lib/canvas'
import { useElementSize } from '../lib/dom'
import { clamp, formatTimeDetailed } from '../lib/format'
import { type TranslationMap, useI18n } from '../lib/i18n'

export interface SeamInspectorProps {
  preview: SeamPreviewData | null
  seamMetrics?: SeamMetrics | null
  regime?: AnalysisRegime | null
  start: number
  end: number
  duration: number
  crossfadeMs: number
  curve: CrossfadeCurve
  disabled?: boolean
  defaultFineTuneOpen?: boolean
  onChangeStart: (nextStart: number) => void
  onChangeEnd: (nextEnd: number) => void
  onSnapBoundary: (which: 'start' | 'end') => void
  onChangeCrossfade: (ms: number) => void
  onChangeCurve: (curve: CrossfadeCurve) => void
}

const NUDGE_STEPS_MS = [-10, -1, 1, 10] as const

function normalizePercent(value: number): number {
  if (!Number.isFinite(value)) return Number.NaN
  const scaled = Math.abs(value) <= 1.001 ? value * 100 : value
  return clamp(scaled, 0, 100)
}

function formatSeamQuality(
  preview: SeamPreviewData | null,
  t: TranslationMap,
): { label: string; score: string; tone: 'is-good' | 'is-mid' | 'is-bad' | ''; tooltip?: string } {
  if (!preview) {
    return { label: '', score: '—', tone: '' }
  }
  const align = normalizePercent(preview.phaseCorrelation)
  const smooth = normalizePercent(preview.seamContinuity)
  if (!Number.isFinite(align) && !Number.isFinite(smooth)) {
    return { label: '', score: '—', tone: '' }
  }
  const alignPct = Math.round(Number.isFinite(align) ? align : smooth)
  const smoothPct = Math.round(Number.isFinite(smooth) ? smooth : align)
  const combined = Math.round(clamp(alignPct * 0.45 + smoothPct * 0.55, 0, 100))
  const tone = combined >= 82 ? 'is-good' : combined >= 60 ? 'is-mid' : 'is-bad'
  const label =
    tone === 'is-good'
      ? t.seamQualitySeamless
      : tone === 'is-mid'
        ? t.seamQualityGood
        : t.seamQualityRough
  const tooltip = `${t.seamMetricAlignment} ${alignPct}% · ${t.seamMetricSmoothness} ${smoothPct}%`
  return { label, score: `${combined}%`, tone, tooltip }
}

function drawWaveRegionFill(
  ctx: CanvasRenderingContext2D,
  samples: number[],
  padX: number,
  plotW: number,
  midY: number,
  halfH: number,
  amplitudeScale: number,
  fillStyle: CanvasGradient | string,
) {
  if (samples.length < 2) return
  ctx.save()
  ctx.beginPath()
  const lastIdx = samples.length - 1
  ctx.moveTo(padX, midY)
  for (let i = 0; i < samples.length; i += 1) {
    const x = padX + (i / lastIdx) * plotW
    const y = midY - clamp(samples[i] * amplitudeScale, -1, 1) * halfH
    ctx.lineTo(x, y)
  }
  ctx.lineTo(padX + plotW, midY)
  ctx.closePath()
  ctx.fillStyle = fillStyle
  ctx.fill()
  ctx.restore()
}

function drawPolyline(
  ctx: CanvasRenderingContext2D,
  samples: number[],
  padX: number,
  plotW: number,
  midY: number,
  halfH: number,
  amplitudeScale: number,
  strokeStyle: CanvasGradient | string,
  lineWidth: number,
  glowColor?: string,
) {
  if (samples.length < 2) return
  ctx.save()
  ctx.beginPath()
  ctx.strokeStyle = strokeStyle
  ctx.lineWidth = lineWidth
  ctx.lineJoin = 'round'
  ctx.lineCap = 'round'
  if (glowColor) {
    ctx.shadowColor = glowColor
    ctx.shadowBlur = 7
  }

  const lastIdx = samples.length - 1
  for (let i = 0; i < samples.length; i += 1) {
    const x = padX + (i / lastIdx) * plotW
    const y = midY - clamp(samples[i] * amplitudeScale, -1, 1) * halfH
    if (i === 0) ctx.moveTo(x, y)
    else ctx.lineTo(x, y)
  }
  ctx.stroke()
  ctx.restore()
}

function drawCrossfadeGuides(
  ctx: CanvasRenderingContext2D,
  fadeStartX: number,
  fadeEndX: number,
  plotTop: number,
  plotBottom: number,
  curve: CrossfadeCurve,
) {
  const span = fadeEndX - fadeStartX
  if (span < 12) return
  const steps = Math.max(16, Math.min(48, Math.round(span / 4)))
  const height = plotBottom - plotTop

  const drawCurve = (incoming: boolean, color: string) => {
    ctx.save()
    ctx.beginPath()
    ctx.strokeStyle = color
    ctx.lineWidth = 1.25
    ctx.setLineDash([4, 4])
    for (let i = 0; i <= steps; i += 1) {
      const u = i / steps
      const gain =
        curve === 'equalPower'
          ? incoming
            ? Math.sin(u * Math.PI * 0.5)
            : Math.cos(u * Math.PI * 0.5)
          : incoming
            ? u
            : 1 - u
      const x = fadeStartX + u * span
      const y = plotBottom - gain * height
      if (i === 0) ctx.moveTo(x, y)
      else ctx.lineTo(x, y)
    }
    ctx.stroke()
    ctx.restore()
  }

  drawCurve(false, 'rgba(240, 164, 68, 0.34)')
  drawCurve(true, 'rgba(96, 180, 248, 0.34)')
}

function drawCanvasPill(
  ctx: CanvasRenderingContext2D,
  text: string,
  centerX: number,
  topY: number,
  canvasWidth: number,
  bgColor: string,
  borderColor: string,
  textColor: string,
): { left: number; right: number } {
  ctx.save()
  ctx.font = '600 10.5px "Segoe UI", system-ui, -apple-system, sans-serif'
  const textW = ctx.measureText(text).width
  const padX = 7
  const pillW = textW + padX * 2
  const pillH = 18
  const minX = 8
  const maxX = Math.max(minX, canvasWidth - pillW - 8)
  const x = clamp(centerX - pillW / 2, minX, maxX)

  drawRoundedRect(ctx, x, topY, pillW, pillH, 9)
  ctx.fillStyle = bgColor
  ctx.fill()
  ctx.strokeStyle = borderColor
  ctx.lineWidth = 1
  ctx.stroke()

  ctx.fillStyle = textColor
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  ctx.fillText(text, x + pillW / 2, topY + pillH / 2 + 0.5)
  ctx.restore()
  return { left: x, right: x + pillW }
}

export function SeamInspector({
  preview,
  seamMetrics = null,
  start,
  end,
  duration,
  crossfadeMs,
  curve,
  disabled = false,
  defaultFineTuneOpen = false,
  onChangeStart,
  onChangeEnd,
  onSnapBoundary,
  onChangeCrossfade,
  onChangeCurve,
}: SeamInspectorProps) {
  const { t } = useI18n()
  const scopeWrapRef = useRef<HTMLDivElement | null>(null)
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const size = useElementSize(scopeWrapRef)
  const [fineTuneOpen, setFineTuneOpen] = useState(defaultFineTuneOpen)

  const maxMs = computeMaxCrossfadeMs(start, end)
  const clampedCrossfade = clamp(Math.round(crossfadeMs), 5, maxMs)
  const crossfadePct = maxMs > 5 ? clamp(((clampedCrossfade - 5) / (maxMs - 5)) * 100, 0, 100) : 0

  useEffect(() => {
    const ctx = prepareCanvas2d(canvasRef.current, size.width, size.height)
    if (!ctx) return

    const { width, height } = size
    const padX = 14
    const topBarH = 26
    const bottomPad = 14
    const plotW = Math.max(1, width - padX * 2)
    const plotTop = topBarH + 4
    const plotBottom = Math.max(plotTop + 20, height - bottomPad)
    const midY = (plotTop + plotBottom) / 2
    const halfH = Math.max(10, (plotBottom - plotTop) / 2 - 4)

    const bgGrad = ctx.createLinearGradient(0, 0, 0, height)
    bgGrad.addColorStop(0, '#080a0f')
    bgGrad.addColorStop(0.55, '#0d111a')
    bgGrad.addColorStop(1, '#080a0f')
    ctx.fillStyle = bgGrad
    ctx.fillRect(0, 0, width, height)

    ctx.strokeStyle = 'rgba(255, 255, 255, 0.03)'
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(padX, midY - halfH * 0.55)
    ctx.lineTo(width - padX, midY - halfH * 0.55)
    ctx.moveTo(padX, midY + halfH * 0.55)
    ctx.lineTo(width - padX, midY + halfH * 0.55)
    ctx.stroke()

    ctx.strokeStyle = 'rgba(236, 239, 244, 0.12)'
    ctx.beginPath()
    ctx.moveTo(padX, midY)
    ctx.lineTo(width - padX, midY)
    ctx.stroke()

    if (!preview || preview.blended.length < 2) return

    const fadeStartRatio = clamp(preview.crossfadeStartRatio, 0, 1)
    const fadeEndRatio = clamp(preview.crossfadeEndRatio, fadeStartRatio, 1)
    const fadeStartX = padX + fadeStartRatio * plotW
    const fadeEndX = padX + fadeEndRatio * plotW
    const fadeMidX = (fadeStartX + fadeEndX) / 2

    if (fadeStartX > 0) {
      ctx.fillStyle = 'rgba(240, 164, 68, 0.035)'
      ctx.fillRect(0, 0, fadeStartX, height)
    }
    if (fadeEndX < width) {
      ctx.fillStyle = 'rgba(96, 180, 248, 0.035)'
      ctx.fillRect(fadeEndX, 0, width - fadeEndX, height)
    }

    if (fadeEndX > fadeStartX) {
      const fadeGrad = ctx.createLinearGradient(fadeStartX, 0, fadeEndX, 0)
      fadeGrad.addColorStop(0, 'rgba(240, 164, 68, 0.09)')
      fadeGrad.addColorStop(0.5, 'rgba(241, 244, 249, 0.075)')
      fadeGrad.addColorStop(1, 'rgba(96, 180, 248, 0.09)')
      ctx.fillStyle = fadeGrad
      ctx.fillRect(fadeStartX, 0, fadeEndX - fadeStartX, height)

      ctx.save()
      ctx.strokeStyle = 'rgba(240, 164, 68, 0.3)'
      ctx.lineWidth = 1
      ctx.setLineDash([3, 3])
      ctx.beginPath()
      ctx.moveTo(fadeStartX, topBarH)
      ctx.lineTo(fadeStartX, height - 4)
      ctx.stroke()

      ctx.strokeStyle = 'rgba(96, 180, 248, 0.3)'
      ctx.beginPath()
      ctx.moveTo(fadeEndX, topBarH)
      ctx.lineTo(fadeEndX, height - 4)
      ctx.stroke()

      ctx.strokeStyle = 'rgba(241, 244, 249, 0.22)'
      ctx.setLineDash([2, 4])
      ctx.beginPath()
      ctx.moveTo(fadeMidX, topBarH + 2)
      ctx.lineTo(fadeMidX, height - 4)
      ctx.stroke()
      ctx.restore()

      drawCrossfadeGuides(ctx, fadeStartX, fadeEndX, plotTop + 4, plotBottom - 4, curve)
    }

    let peakAbs = 0
    for (const series of [preview.tail, preview.head, preview.blended]) {
      for (const s of series) {
        const a = Math.abs(s)
        if (a > peakAbs) peakAbs = a
      }
    }
    const amplitudeScale = peakAbs > 0.001 ? Math.min(3.2, 0.88 / peakAbs) : 1

    const waveFillGrad = ctx.createLinearGradient(padX, 0, padX + plotW, 0)
    waveFillGrad.addColorStop(0, 'rgba(240, 164, 68, 0.16)')
    waveFillGrad.addColorStop(fadeStartRatio, 'rgba(240, 164, 68, 0.13)')
    waveFillGrad.addColorStop((fadeStartRatio + fadeEndRatio) * 0.5, 'rgba(241, 244, 249, 0.14)')
    waveFillGrad.addColorStop(fadeEndRatio, 'rgba(96, 180, 248, 0.13)')
    waveFillGrad.addColorStop(1, 'rgba(96, 180, 248, 0.16)')
    drawWaveRegionFill(ctx, preview.blended, padX, plotW, midY, halfH, amplitudeScale, waveFillGrad)

    if (fadeEndX > fadeStartX + 4) {
      ctx.save()
      ctx.beginPath()
      ctx.rect(fadeStartX, plotTop - 2, fadeEndX - fadeStartX, plotBottom - plotTop + 4)
      ctx.clip()

      const tailFade = ctx.createLinearGradient(fadeStartX, 0, fadeEndX, 0)
      tailFade.addColorStop(0, 'rgba(240, 164, 68, 0.48)')
      tailFade.addColorStop(1, 'rgba(240, 164, 68, 0.06)')
      drawPolyline(ctx, preview.tail, padX, plotW, midY, halfH, amplitudeScale, tailFade, 1.15)

      const headFade = ctx.createLinearGradient(fadeStartX, 0, fadeEndX, 0)
      headFade.addColorStop(0, 'rgba(96, 180, 248, 0.06)')
      headFade.addColorStop(1, 'rgba(96, 180, 248, 0.48)')
      drawPolyline(ctx, preview.head, padX, plotW, midY, halfH, amplitudeScale, headFade, 1.15)
      ctx.restore()
    }

    const waveStrokeGrad = ctx.createLinearGradient(padX, 0, padX + plotW, 0)
    waveStrokeGrad.addColorStop(0, '#f0a444')
    waveStrokeGrad.addColorStop(Math.max(0, fadeStartRatio - 0.02), '#f0a444')
    waveStrokeGrad.addColorStop(fadeStartRatio, '#f6f8fc')
    waveStrokeGrad.addColorStop(fadeEndRatio, '#f6f8fc')
    waveStrokeGrad.addColorStop(Math.min(1, fadeEndRatio + 0.02), '#60b4f8')
    waveStrokeGrad.addColorStop(1, '#60b4f8')

    drawPolyline(
      ctx,
      preview.blended,
      padX,
      plotW,
      midY,
      halfH,
      amplitudeScale,
      waveStrokeGrad,
      2.1,
      'rgba(241, 244, 249, 0.24)',
    )

    const crossfadePillText = `${t.seamCrossfade} · ${clampedCrossfade} ${t.unitMs}`
    const pill = drawCanvasPill(
      ctx,
      crossfadePillText,
      fadeMidX,
      6,
      width,
      'rgba(18, 23, 33, 0.88)',
      'rgba(241, 244, 249, 0.16)',
      '#e5eaf2',
    )

    ctx.save()
    ctx.font = '600 10px "Segoe UI", system-ui, -apple-system, sans-serif'
    ctx.textBaseline = 'middle'

    const leftW = ctx.measureText(t.seamLegendTail).width
    if (pill.left > leftW + 18) {
      ctx.fillStyle = 'rgba(240, 164, 68, 0.88)'
      ctx.textAlign = 'left'
      ctx.fillText(t.seamLegendTail, 10, 15)
    }

    const rightW = ctx.measureText(t.seamLegendHead).width
    if (width - pill.right > rightW + 18) {
      ctx.fillStyle = 'rgba(96, 180, 248, 0.88)'
      ctx.textAlign = 'right'
      ctx.fillText(t.seamLegendHead, width - 10, 15)
    }
    ctx.restore()
  }, [preview, size, clampedCrossfade, curve, t])

  const seamQuality = formatSeamQuality(preview, t)
  const showVocalWarning =
    seamMetrics != null &&
    Number.isFinite(seamMetrics.vocalCutRisk) &&
    seamMetrics.vocalCutRisk >= 0.25

  const boundaryRows = [
    {
      which: 'start' as const,
      dotClass: 'boundary-dot--head',
      label: t.seamStart,
      value: start,
      nudgeAria: t.seamNudgeStartAria,
      snapAria: t.seamSnapStartAria,
      onNudge: (step: number) => onChangeStart(clamp(start + step / 1000, 0, Math.max(0, end - 0.1))),
    },
    {
      which: 'end' as const,
      dotClass: 'boundary-dot--tail',
      label: t.seamEnd,
      value: end,
      nudgeAria: t.seamNudgeEndAria,
      snapAria: t.seamSnapEndAria,
      onNudge: (step: number) => onChangeEnd(clamp(end + step / 1000, start + 0.1, duration)),
    },
  ]

  return (
    <section className="panel seam-panel" aria-label={t.seamRegionAria}>
      <div className="panel-header">
        <div className="seam-header-left">
          <h2 className="panel-title">{t.seamTitle}</h2>
          <div className="seam-scope-legend" aria-label={t.seamLegendAria}>
            <span className="seam-legend-item">
              <i className="seam-swatch seam-swatch--tail" aria-hidden="true" />
              {t.seamLegendTail}
            </span>
            <span className="seam-legend-item">
              <i className="seam-swatch seam-swatch--blended" aria-hidden="true" />
              {t.seamLegendBlended}
            </span>
            <span className="seam-legend-item">
              <i className="seam-swatch seam-swatch--head" aria-hidden="true" />
              {t.seamLegendHead}
            </span>
          </div>
        </div>
        <div className="seam-metrics">
          {showVocalWarning && (
            <span className="seam-metric is-warn-badge">
              <AlertTriangle size={11} strokeWidth={2} aria-hidden="true" />
              <span>{t.seamVocalWarning}</span>
            </span>
          )}
          <span className={`seam-metric ${seamQuality.tone}`} title={seamQuality.tooltip}>
            {seamQuality.tone && <i className="quality-dot" aria-hidden="true" />}
            {seamQuality.label && <span>{seamQuality.label}</span>}
            <strong>{seamQuality.score}</strong>
          </span>
        </div>
      </div>

      <div className="seam-grid">
        <div className="seam-scope">
          <div className="seam-scope-canvas-wrap" ref={scopeWrapRef}>
            <canvas ref={canvasRef} className="seam-scope-canvas" aria-label={t.seamScopeAria} />
          </div>
        </div>

        <div className="seam-controls">
          <div className="seam-control-group">
            <div className="seam-slider-row">
              <div className="boundary-row-head">
                <label htmlFor="seam-crossfade-slider" className="boundary-label">
                  {t.seamCrossfade}
                </label>
                <output htmlFor="seam-crossfade-slider" className="boundary-value">
                  {clampedCrossfade} {t.unitMs}
                </output>
              </div>
              <input
                id="seam-crossfade-slider"
                className="studio-range"
                type="range"
                min={5}
                max={maxMs}
                step={1}
                value={clampedCrossfade}
                disabled={disabled}
                style={{ '--range-progress': `${crossfadePct.toFixed(1)}%` } as React.CSSProperties}
                onChange={(event) => onChangeCrossfade(Number(event.target.value))}
              />
            </div>

            <div className="seam-curve-row">
              <span className="boundary-label">{t.seamCurve}</span>
              <div className="curve-toggle" role="group" aria-label={t.seamCurveGroupAria}>
                <button
                  type="button"
                  className={`curve-toggle-btn ${curve === 'constantGain' ? 'is-active' : ''}`}
                  aria-pressed={curve === 'constantGain'}
                  disabled={disabled}
                  title={t.seamCurveConstantGainTitle}
                  onClick={() => onChangeCurve('constantGain')}
                >
                  {t.seamCurveLinear}
                </button>
                <button
                  type="button"
                  className={`curve-toggle-btn ${curve === 'equalPower' ? 'is-active' : ''}`}
                  aria-pressed={curve === 'equalPower'}
                  disabled={disabled}
                  title={t.seamCurveEqualPowerTitle}
                  onClick={() => onChangeCurve('equalPower')}
                >
                  {t.seamCurveSmooth}
                </button>
              </div>
            </div>
          </div>

          <div className="seam-finetune-section">
            <button
              type="button"
              className={`seam-finetune-toggle ${fineTuneOpen ? 'is-open' : ''}`}
              aria-expanded={fineTuneOpen}
              aria-controls="seam-fine-tune-panel"
              title={t.seamFineTuneTitle}
              disabled={disabled}
              onClick={() => setFineTuneOpen((prev) => !prev)}
            >
              <span className="seam-finetune-toggle-label">
                <SlidersHorizontal size={12} strokeWidth={1.9} aria-hidden="true" />
                <span>{t.seamFineTune}</span>
              </span>
              <ChevronDown
                size={13}
                strokeWidth={2}
                className={`seam-finetune-chevron ${fineTuneOpen ? 'is-open' : ''}`}
                aria-hidden="true"
              />
            </button>

            {fineTuneOpen && (
              <div id="seam-fine-tune-panel" className="seam-finetune-body">
                {boundaryRows.map((row) => (
                  <div key={row.which} className="boundary-row">
                    <div className="boundary-row-head">
                      <span className="boundary-label">
                        <i className={`boundary-dot ${row.dotClass}`} aria-hidden="true" />
                        {row.label}
                      </span>
                      <output className="boundary-value">{formatTimeDetailed(row.value)}</output>
                    </div>
                    <div className="nudge-group" role="group" aria-label={row.nudgeAria}>
                      {NUDGE_STEPS_MS.map((step) => (
                        <button
                          key={step}
                          type="button"
                          className="nudge-btn"
                          disabled={disabled}
                          title={`${step > 0 ? `+${step}` : step} ${t.unitMs}`}
                          onClick={() => row.onNudge(step)}
                        >
                          {step > 0 ? `+${step}` : step}
                        </button>
                      ))}
                      <button
                        type="button"
                        className="btn btn--secondary btn--icon nudge-snap-btn"
                        disabled={disabled}
                        title={t.seamSnapTitle}
                        aria-label={row.snapAria}
                        onClick={() => onSnapBoundary(row.which)}
                      >
                        <Magnet size={13} strokeWidth={1.85} aria-hidden="true" />
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      </div>
    </section>
  )
}
