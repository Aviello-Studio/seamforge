import type React from 'react'
import { memo, useEffect, useRef, useState } from 'react'
import { AlertTriangle, ChevronDown, Magnet, SlidersHorizontal } from 'lucide-react'
import type { CrossfadeCurve, SeamMetrics, SeamPreviewData } from '../api/types'
import {
  computeMaxCrossfadeMs,
  hasVocalCutRisk,
  MIN_CROSSFADE_MS,
  MIN_LOOP_GAP_SEC,
  toPercent,
} from '../lib/analysis'
import { prepareCanvas2d } from '../lib/canvas'
import { useElementSize } from '../lib/dom'
import { clamp, formatTimeDetailed } from '../lib/format'
import { type TranslationMap, useI18n } from '../lib/i18n'
import { drawSeamScope } from '../lib/seamScopeDraw'

export interface SeamInspectorProps {
  preview: SeamPreviewData | null
  seamMetrics?: SeamMetrics | null
  start: number
  end: number
  duration: number
  crossfadeMs: number
  curve: CrossfadeCurve
  isFullTrack?: boolean
  disabled?: boolean
  defaultFineTuneOpen?: boolean
  onChangeStart: (nextStart: number) => void
  onChangeEnd: (nextEnd: number) => void
  onSnapBoundary: (which: 'start' | 'end') => void
  onChangeCrossfade: (ms: number) => void
  /** Fired when the user finishes adjusting the crossfade slider (pointer-up, key-up, blur). */
  onCommitCrossfade?: (ms: number) => void
  onChangeCurve: (curve: CrossfadeCurve) => void
}

const NUDGE_STEPS_MS = [-10, -1, 1, 10] as const

function formatSeamQuality(
  preview: SeamPreviewData | null,
  t: TranslationMap,
): { label: string; score: string; tone: 'is-good' | 'is-mid' | 'is-bad' | ''; tooltip?: string } {
  if (!preview) {
    return { label: '', score: '—', tone: '' }
  }
  const hasAlign = Number.isFinite(preview.phaseCorrelation)
  const hasSmooth = Number.isFinite(preview.seamContinuity)
  if (!hasAlign && !hasSmooth) {
    return { label: '', score: '—', tone: '' }
  }
  const alignPct = toPercent(hasAlign ? preview.phaseCorrelation : preview.seamContinuity)
  const smoothPct = toPercent(hasSmooth ? preview.seamContinuity : preview.phaseCorrelation)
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

export const SeamInspector = memo(function SeamInspector({
  preview,
  seamMetrics = null,
  start,
  end,
  duration,
  crossfadeMs,
  curve,
  isFullTrack = false,
  disabled = false,
  defaultFineTuneOpen = false,
  onChangeStart,
  onChangeEnd,
  onSnapBoundary,
  onChangeCrossfade,
  onCommitCrossfade,
  onChangeCurve,
}: SeamInspectorProps) {
  const { t } = useI18n()
  const scopeWrapRef = useRef<HTMLDivElement | null>(null)
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const crossfadeDirtyRef = useRef(false)
  const size = useElementSize(scopeWrapRef)
  const [fineTuneOpen, setFineTuneOpen] = useState(defaultFineTuneOpen)

  const commitCrossfadeIfDirty = (ms: number) => {
    if (!crossfadeDirtyRef.current) return
    crossfadeDirtyRef.current = false
    onCommitCrossfade?.(ms)
  }

  const maxMs = computeMaxCrossfadeMs(start, end, isFullTrack)
  const clampedCrossfade = clamp(Math.round(crossfadeMs), MIN_CROSSFADE_MS, maxMs)
  const crossfadePct =
    maxMs > MIN_CROSSFADE_MS
      ? clamp(((clampedCrossfade - MIN_CROSSFADE_MS) / (maxMs - MIN_CROSSFADE_MS)) * 100, 0, 100)
      : 0

  useEffect(() => {
    const ctx = prepareCanvas2d(canvasRef.current, size.width, size.height)
    if (!ctx) return
    drawSeamScope(ctx, {
      width: size.width,
      height: size.height,
      preview,
      clampedCrossfade,
      curve,
      crossfadeLabel: t.seamCrossfade,
      unitMs: t.unitMs,
      legendTail: t.seamLegendTail,
      legendHead: t.seamLegendHead,
    })
  }, [preview, size, clampedCrossfade, curve, t])

  const seamQuality = formatSeamQuality(preview, t)
  const showVocalWarning = hasVocalCutRisk(seamMetrics)

  const boundaryRows = [
    {
      which: 'start' as const,
      dotClass: 'boundary-dot--head',
      label: t.seamStart,
      value: start,
      nudgeAria: t.seamNudgeStartAria,
      snapAria: t.seamSnapStartAria,
      onNudge: (step: number) =>
        onChangeStart(clamp(start + step / 1000, 0, Math.max(0, end - MIN_LOOP_GAP_SEC))),
    },
    {
      which: 'end' as const,
      dotClass: 'boundary-dot--tail',
      label: t.seamEnd,
      value: end,
      nudgeAria: t.seamNudgeEndAria,
      snapAria: t.seamSnapEndAria,
      onNudge: (step: number) =>
        onChangeEnd(clamp(end + step / 1000, start + MIN_LOOP_GAP_SEC, duration)),
    },
  ]

  return (
    <section className="panel" aria-label={t.seamRegionAria}>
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
            <canvas
              ref={canvasRef}
              className="seam-scope-canvas"
              role="img"
              aria-label={t.seamScopeAria}
            />
          </div>
        </div>

        <div className="seam-controls">
          <div className="seam-control-group">
            <div className="seam-slider-row">
              <div className="boundary-row-head">
                <label htmlFor="seam-crossfade-slider" className="boundary-label">
                  {t.seamCrossfade}
                </label>
                <output
                  htmlFor="seam-crossfade-slider"
                  className="boundary-value"
                  aria-label={`${t.seamCrossfade}: ${clampedCrossfade} ${t.unitMs}`}
                >
                  {clampedCrossfade} {t.unitMs}
                </output>
              </div>
              <input
                id="seam-crossfade-slider"
                className="studio-range"
                type="range"
                min={MIN_CROSSFADE_MS}
                max={maxMs}
                step={1}
                value={clampedCrossfade}
                aria-valuetext={`${clampedCrossfade} ${t.unitMs}`}
                disabled={disabled}
                style={{ '--range-progress': `${crossfadePct.toFixed(1)}%` } as React.CSSProperties}
                onChange={(event) => {
                  crossfadeDirtyRef.current = true
                  onChangeCrossfade(Number(event.target.value))
                }}
                onPointerUp={(event) => commitCrossfadeIfDirty(Number(event.currentTarget.value))}
                onKeyUp={(event) => commitCrossfadeIfDirty(Number(event.currentTarget.value))}
                onBlur={(event) => commitCrossfadeIfDirty(Number(event.currentTarget.value))}
              />
            </div>

            <div className="seam-curve-block">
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
              <p className="seam-curve-hint">
                {curve === 'constantGain' ? t.seamCurveConstantGainTitle : t.seamCurveEqualPowerTitle}
              </p>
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
                      <output
                        className="boundary-value"
                        aria-label={`${row.label}: ${formatTimeDetailed(row.value)}`}
                      >
                        {formatTimeDetailed(row.value)}
                      </output>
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
                      <span className="nudge-unit" aria-hidden="true">
                        {t.unitMs}
                      </span>
                      <button
                        type="button"
                        className="btn btn--icon nudge-snap-btn"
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
})
