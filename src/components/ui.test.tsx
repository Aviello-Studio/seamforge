import { useRef } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it, vi } from 'vitest'
import type { LoopCandidate } from '../api/types'
import { I18nProvider } from '../lib/i18n'
import { CandidateSidebar } from './CandidateSidebar'
import { SeamInspector } from './SeamInspector'
import { WaveformCanvas } from './WaveformCanvas'

const SAMPLE_CANDIDATE: LoopCandidate = {
  id: 1,
  start: 2.0,
  end: 10.5,
  loopDuration: 8.5,
  confidence: 92,
  crossfadeMs: 1150,
  curve: 'equalPower',
  bars: 4,
  diagnostics: {
    harmony: 0.94,
    recurrence: 0.89,
    rhythm: 0.91,
    phase: 0.96,
    timbre: 0.87,
  },
  seamMetrics: {
    subBassCorr: 0.9,
    energyJumpDb: 0.5,
    spectralDist: 0.11,
    vocalCutRisk: 0.32,
    beatJitterMs: 4.5,
    barPhaseErr: 0,
  },
  barPhase: 2,
}

describe('CandidateSidebar SSR smoke', () => {
  it('renders AnalysisMode buttons, odd-meter 7/8, regime badge, and timbre diagnostics', () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <CandidateSidebar
          candidates={[SAMPLE_CANDIDATE]}
          selectedId={1}
          analyzing={false}
          progress={0}
          progressStage=""
          bpm={134.5}
          beatsPerBar={7}
          hasAudio={true}
          analysisMode="vocal"
          regime="metered"
          meterConfidence={0.88}
          bpmConfidence={0.94}
          onChangeAnalysisMode={vi.fn()}
          onAnalyze={vi.fn()}
          onCancelAnalysis={vi.fn()}
          onSelectCandidate={vi.fn()}
        />
      </I18nProvider>,
    )

    expect(html).toContain('Auto')
    expect(html).toContain('Rhythm')
    expect(html).toContain('Vocal')
    expect(html).toContain('Ambient')
    expect(html).toContain('Metered')
    expect(html).toContain('134.5 BPM · 7/8')
    expect(html).toContain('Timbre')
    expect(html).toContain('87%')
    expect(html).toContain('Bar phase +2')
    expect(html).toContain('Vocal risk 32%')
  })

  it('hides BPM and meter on beatlessContinuous regime', () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <CandidateSidebar
          candidates={[{ ...SAMPLE_CANDIDATE, bars: null }]}
          selectedId={1}
          analyzing={false}
          progress={0}
          progressStage=""
          bpm={120.0}
          beatsPerBar={4}
          hasAudio={true}
          analysisMode="ambient"
          regime="beatlessContinuous"
          onChangeAnalysisMode={vi.fn()}
          onAnalyze={vi.fn()}
          onCancelAnalysis={vi.fn()}
          onSelectCandidate={vi.fn()}
        />
      </I18nProvider>,
    )

    expect(html).toContain('Beatless')
    expect(html).not.toContain('120.0 BPM')
    expect(html).not.toContain('4/4')
    expect(html).not.toContain('Bar phase')
  })
})

describe('SeamInspector SSR smoke', () => {
  it('allows crossfade slider up to 1200 ms and renders SeamMetrics telemetry', () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <SeamInspector
          preview={null}
          seamMetrics={SAMPLE_CANDIDATE.seamMetrics}
          regime="metered"
          start={2.0}
          end={10.5}
          duration={20.0}
          crossfadeMs={1150}
          curve="equalPower"
          onChangeStart={vi.fn()}
          onChangeEnd={vi.fn()}
          onSnapBoundary={vi.fn()}
          onChangeCrossfade={vi.fn()}
          onChangeCurve={vi.fn()}
        />
      </I18nProvider>,
    )

    expect(html).toContain('max="1200"')
    expect(html).toContain('1150 ms')
    expect(html).toContain('Sub-bass')
    expect(html).toContain('90%')
    expect(html).toContain('0.5 dB')
    expect(html).toContain('4.5 ms')
    expect(html).toContain('0 beats')
  })

  it('masks rhythmic telemetry with em-dash on beatlessContinuous or null metrics', () => {
    const beatlessHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <SeamInspector
          preview={null}
          seamMetrics={SAMPLE_CANDIDATE.seamMetrics}
          regime="beatlessContinuous"
          start={0}
          end={10}
          duration={20}
          crossfadeMs={600}
          curve="equalPower"
          onChangeStart={vi.fn()}
          onChangeEnd={vi.fn()}
          onSnapBoundary={vi.fn()}
          onChangeCrossfade={vi.fn()}
          onChangeCurve={vi.fn()}
        />
      </I18nProvider>,
    )

    expect(beatlessHtml).toContain('90%')
    expect(beatlessHtml).not.toContain('4.5 ms')
    expect(beatlessHtml).not.toContain('0 beats')

    const nullHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <SeamInspector
          preview={null}
          seamMetrics={null}
          regime="metered"
          start={0}
          end={1}
          duration={10}
          crossfadeMs={40}
          curve="constantGain"
          onChangeStart={vi.fn()}
          onChangeEnd={vi.fn()}
          onSnapBoundary={vi.fn()}
          onChangeCrossfade={vi.fn()}
          onChangeCurve={vi.fn()}
        />
      </I18nProvider>,
    )

    expect(nullHtml).toContain('max="450"')
    expect(nullHtml).toContain('—')
  })
})

describe('WaveformCanvas SSR smoke', () => {
  function WaveformHarness({ regime }: { regime: 'metered' | 'beatlessContinuous' }) {
    const playheadRef = useRef(0)
    return (
      <I18nProvider initialLocale="en">
        <WaveformCanvas
          peaks={[
            [-0.5, 0.5],
            [-0.4, 0.4],
          ]}
          duration={10}
          start={1}
          end={5}
          crossfadeMs={40}
          playheadRef={playheadRef}
          isPlaying={false}
          beatTimes={[0.5, 1.0, 1.5, 2.0]}
          beatsPerBar={4}
          downbeatOffset={1}
          regime={regime}
          showBeats={true}
          onChangeBounds={vi.fn()}
          onSeek={vi.fn()}
          onToggleBeats={vi.fn()}
        />
      </I18nProvider>
    )
  }

  it('disables Beats toggle on beatlessContinuous even with non-empty beatTimes', () => {
    const beatlessHtml = renderToStaticMarkup(<WaveformHarness regime="beatlessContinuous" />)
    expect(beatlessHtml).toContain('Beatless / ambient track — rhythmic beat grid hidden')
    expect(beatlessHtml).toMatch(
      /<button[^>]*disabled=""[^>]*aria-pressed="false"[^>]*title="Beatless[^"]*"[^>]*>[\s\S]*<span>Beats<\/span><\/button>/,
    )

    const meteredHtml = renderToStaticMarkup(<WaveformHarness regime="metered" />)
    expect(meteredHtml).toContain('Show or hide beat grid')
    expect(meteredHtml).toContain('aria-pressed="true"')
  })
})
