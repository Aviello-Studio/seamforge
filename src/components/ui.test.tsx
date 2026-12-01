import { useRef } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it, vi } from 'vitest'
import type { ExportMode, LoopCandidate } from '../api/types'
import { I18nProvider } from '../lib/i18n'
import { CandidateSidebar } from './CandidateSidebar'
import { SeamInspector } from './SeamInspector'
import { TransportBar } from './TransportBar'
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
  it('renders AnalysisMode buttons, odd-meter 7/8, 4 core musical metrics, and vocal warning', () => {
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
    expect(html).toContain('134.5 BPM · 7/8')
    expect(html).toContain('Melody')
    expect(html).toContain('Sound')
    expect(html).toContain('Seam')
    expect(html).toContain('87%')
    expect(html).toContain('Cuts vocal')
    expect(html).not.toContain('Phrase')
    expect(html).not.toContain('Bar phase')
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
  })
})

describe('SeamInspector SSR smoke', () => {
  it('allows crossfade slider up to 1200 ms, shows localized blend controls, and hides noisy DSP telemetry', () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <SeamInspector
          preview={{
            tail: [0, 0.2, 0],
            head: [0, 0.2, 0],
            blended: [0, 0.2, 0],
            crossfadeStartRatio: 0.2,
            crossfadeEndRatio: 0.8,
            phaseCorrelation: 0.91,
            seamContinuity: 0.88,
            loopDuration: 8.5,
          }}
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
    expect(html).toContain('Match')
    expect(html).toContain('91%')
    expect(html).toContain('Smoothness')
    expect(html).toContain('88%')
    expect(html).toContain('Cuts vocal')
    expect(html).toContain('Linear')
    expect(html).toContain('Smooth')
    expect(html).not.toContain('Sub-bass')
    expect(html).not.toContain('Energy')
    expect(html).not.toContain('Beat jitter')
  })

  it('hides vocal warning when vocal risk is low and handles null preview safely', () => {
    const cleanHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <SeamInspector
          preview={null}
          seamMetrics={{ ...SAMPLE_CANDIDATE.seamMetrics!, vocalCutRisk: 0.05 }}
          regime="beatlessContinuous"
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

    expect(cleanHtml).toContain('max="450"')
    expect(cleanHtml).toContain('—')
    expect(cleanHtml).not.toContain('Cuts vocal')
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

describe('TransportBar SSR smoke', () => {
  function TransportHarness({
    exportMode,
    exporting = false,
    defaultExportMenuOpen = false,
    start = 1.0,
  }: {
    exportMode: ExportMode
    exporting?: boolean
    defaultExportMenuOpen?: boolean
    start?: number
  }) {
    const playheadRef = useRef(2.0)
    const loopOffsetRef = useRef(0.5)
    return (
      <I18nProvider initialLocale="en">
        <TransportBar
          isPlaying={false}
          audioAvailable={true}
          playheadRef={playheadRef}
          loopOffsetRef={loopOffsetRef}
          start={start}
          end={9.0}
          loopDuration={8.0}
          volume={0.85}
          muted={false}
          exportMode={exportMode}
          exportFormat="pcm24"
          exporting={exporting}
          disabled={false}
          statusText=""
          defaultExportMenuOpen={defaultExportMenuOpen}
          onTogglePlay={vi.fn()}
          onAuditionSeam={vi.fn()}
          onSeek={vi.fn()}
          onChangeVolume={vi.fn()}
          onToggleMute={vi.fn()}
          onChangeExportMode={vi.fn()}
          onChangeExportFormat={vi.fn()}
          onExport={vi.fn()}
        />
      </I18nProvider>
    )
  }

  it('renders compact export settings trigger and popover with plain-language hints and WAV quality options', () => {
    const closedHtml = renderToStaticMarkup(<TransportHarness exportMode="taggedWav" />)
    expect(closedHtml).toContain('aria-label="Export settings"')
    expect(closedHtml).toContain('1 file + tags')
    expect(closedHtml).toContain('24-bit')
    expect(closedHtml).not.toContain('id="export-options-popover"')

    const openHtml = renderToStaticMarkup(
      <TransportHarness exportMode="taggedWav" defaultExportMenuOpen={true} />,
    )
    expect(openHtml).toContain('id="export-options-popover"')
    expect(openHtml).toContain('What to export')
    expect(openHtml).toContain('Loop only')
    expect(openHtml).toContain('Intro + Loop (1 tagged file)')
    expect(openHtml).toContain('Intro + Loop (2 separate files)')
    expect(openHtml).toContain('smpl / LOOPSTART')
    expect(openHtml).toContain('Intro 0:01.00 → Loop 0:08.00')
    expect(openHtml).toContain('WAV quality')
    expect(openHtml).toContain('16-bit')
    expect(openHtml).toContain('32-bit float')
  })

  it('shows no-intro note when loop starts at 0:00 and disables controls while exporting', () => {
    const noIntroHtml = renderToStaticMarkup(
      <TransportHarness exportMode="splitIntroLoop" start={0} defaultExportMenuOpen={true} />,
    )
    expect(noIntroHtml).toContain('Loop starts at 0:00 — no intro before loop')

    const exportingHtml = renderToStaticMarkup(
      <TransportHarness exportMode="splitIntroLoop" exporting={true} />,
    )
    expect(exportingHtml).toMatch(/<button[^>]*disabled=""[^>]*aria-label="Export settings"/)
    expect(exportingHtml).toContain('Exporting…')
  })
})
