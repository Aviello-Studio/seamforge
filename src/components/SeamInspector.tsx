import { useEffect, useRef } from 'react'
import { AlertTriangle, Magnet } from 'lucide-react'
import type { AnalysisRegime, CrossfadeCurve, SeamMetrics, SeamPreviewData } from '../api/types'
import { computeMaxCrossfadeMs } from '../lib/analysis'
import { prepareCanvas2d } from '../lib/canvas'
import { useElementSize } from '../lib/dom'
import { clamp, formatTimeDetailed } from '../lib/format'
import { useI18n } from '../lib/i18n'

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
  onChangeStart: (nextStart: number) => void
  onChangeEnd: (nextEnd: number) => void
  onSnapBoundary: (which: 'start' | 'end') => void
  onChangeCrossfade: (ms: number) => void
  onChangeCurve: (curve: CrossfadeCurve) => void
}

const NUDGE_STEPS_MS = [-10, -1, 1, 10] as const

function formatScorePercent(
  value: number,
  goodMin: number,
  midMin: number,
): { label: string; tone: 'is-good' | 'is-mid' | 'is-bad' } {
  if (!Number.isFinite(value)) {
    return { label: '—', tone: 'is-mid' }
  }
  const scaled = Math.abs(value) <= 1.001 ? value * 100 : value
  const pct = Math.round(clamp(scaled, 0, 100))
  const tone = pct >= goodMin ? 'is-good' : pct >= midMin ? 'is-mid' : 'is-bad'
  return { label: `${pct}%`, tone }
}

function drawPolyline(
  ctx: CanvasRenderingContext2D,
  samples: number[],
  padX: number,
  plotW: number,
  midY: number,
  halfH: number,
  amplitudeScale: number,
  strokeStyle: string,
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
    ctx.shadowBlur = 6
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

export function SeamInspector({
  preview,
  seamMetrics = null,
  start,
  end,
  duration,
  crossfadeMs,
  curve,
  disabled = false,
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

  const maxMs = computeMaxCrossfadeMs(start, end)
  const clampedCrossfade = clamp(Math.round(crossfadeMs), 5, maxMs)

  useEffect(() => {
    const ctx = prepareCanvas2d(canvasRef.current, size.width, size.height)
    if (!ctx) return

    const { width, height } = size
    const padX = 14
    const padY = 14
    const plotW = Math.max(1, width - padX * 2)
    const midY = height / 2
    const halfH = Math.max(10, midY - padY)

    const bgGrad = ctx.createLinearGradient(0, 0, 0, height)
    bgGrad.addColorStop(0, '#0b0d11')
    bgGrad.addColorStop(0.5, '#0f1218')
    bgGrad.addColorStop(1, '#0b0d11')
    ctx.fillStyle = bgGrad
    ctx.fillRect(0, 0, width, height)

    ctx.strokeStyle = 'rgba(255, 255, 255, 0.035)'
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(padX, midY - halfH * 0.5)
    ctx.lineTo(width - padX, midY - halfH * 0.5)
    ctx.moveTo(padX, midY + halfH * 0.5)
    ctx.lineTo(width - padX, midY + halfH * 0.5)
    ctx.stroke()

    ctx.strokeStyle = 'rgba(236, 239, 244, 0.12)'
    ctx.beginPath()
    ctx.moveTo(padX, midY)
    ctx.lineTo(width - padX, midY)
    ctx.stroke()

    if (!preview || preview.blended.length < 2) return

    const fadeStartX = padX + clamp(preview.crossfadeStartRatio, 0, 1) * plotW
    const fadeEndX = padX + clamp(preview.crossfadeEndRatio, 0, 1) * plotW

    if (fadeEndX > fadeStartX) {
      const fadeGrad = ctx.createLinearGradient(fadeStartX, 0, fadeEndX, 0)
      fadeGrad.addColorStop(0, 'rgba(229, 154, 60, 0.05)')
      fadeGrad.addColorStop(0.5, 'rgba(229, 154, 60, 0.11)')
      fadeGrad.addColorStop(1, 'rgba(93, 163, 224, 0.06)')
      ctx.fillStyle = fadeGrad
      ctx.fillRect(fadeStartX, 0, fadeEndX - fadeStartX, height)

      ctx.save()
      ctx.strokeStyle = 'rgba(229, 154, 60, 0.32)'
      ctx.lineWidth = 1
      ctx.setLineDash([3, 3])
      ctx.beginPath()
      ctx.moveTo(fadeStartX, 0)
      ctx.lineTo(fadeStartX, height)
      ctx.moveTo(fadeEndX, 0)
      ctx.lineTo(fadeEndX, height)
      ctx.stroke()
      ctx.restore()
    }

    let peakAbs = 0
    for (const series of [preview.tail, preview.head, preview.blended]) {
      for (const s of series) {
        const a = Math.abs(s)
        if (a > peakAbs) peakAbs = a
      }
    }
    const amplitudeScale = peakAbs > 0.001 ? Math.min(3.2, 0.9 / peakAbs) : 1

    drawPolyline(ctx, preview.tail, padX, plotW, midY, halfH, amplitudeScale, 'rgba(229, 154, 60, 0.68)', 1.25)
    drawPolyline(ctx, preview.head, padX, plotW, midY, halfH, amplitudeScale, 'rgba(93, 163, 224, 0.68)', 1.25)
    drawPolyline(
      ctx,
      preview.blended,
      padX,
      plotW,
      midY,
      halfH,
      amplitudeScale,
      '#f1f4f9',
      1.8,
      'rgba(236, 239, 244, 0.28)',
    )
  }, [preview, size])

  const alignmentMetric = preview ? formatScorePercent(preview.phaseCorrelation, 70, 35) : null
  const continuityMetric = preview ? formatScorePercent(preview.seamContinuity, 80, 55) : null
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
              <i className="seam-swatch seam-swatch--head" aria-hidden="true" />
              {t.seamLegendHead}
            </span>
            <span className="seam-legend-item">
              <i className="seam-swatch seam-swatch--blended" aria-hidden="true" />
              {t.seamLegendBlended}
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
          <span className={`seam-metric ${alignmentMetric?.tone ?? ''}`}>
            <span>{t.seamMetricAlignment}</span>
            <strong>{alignmentMetric ? alignmentMetric.label : '—'}</strong>
          </span>
          <span className={`seam-metric ${continuityMetric?.tone ?? ''}`}>
            <span>{t.seamMetricSmoothness}</span>
            <strong>{continuityMetric ? continuityMetric.label : '—'}</strong>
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

          <div className="seam-divider" aria-hidden="true" />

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
        </div>
      </div>
    </section>
  )
}
