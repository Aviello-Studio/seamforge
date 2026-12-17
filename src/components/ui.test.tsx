import { useState } from 'react'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { renderToStaticMarkup } from 'react-dom/server'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type {
  AudioSummary,
  ExportMode,
  LoopCandidate,
  TransitionAnalysisResult,
  TransitionPreviewData,
  WavFormat,
} from '../api/types'
import { computeCrossfadeGuideGain } from '../lib/analysis'
import { isMacPlatform } from '../lib/dom'
import { I18nProvider, preloadLocale, useI18n } from '../lib/i18n'
import { createPlayheadStore } from '../lib/playheadStore'
import { CandidateSidebar } from './CandidateSidebar'
import { ConfirmDialog } from './ConfirmDialog'
import { SeamInspector } from './SeamInspector'
import { ShortcutsDialog } from './ShortcutsDialog'
import { TitleBar } from './TitleBar'
import { TransitionWorkspace } from './TransitionWorkspace'
import { TransportBar } from './TransportBar'
import { TrimModal } from './TrimModal'
import { WaveformCanvas } from './WaveformCanvas'

afterEach(() => {
  cleanup()
})

const SAMPLE_AUDIO: AudioSummary = {
  fileName: 'midnight-pulse.wav',
  filePath: 'C:/audio/midnight-pulse.wav',
  sampleRate: 44100,
  channels: 2,
  duration: 24.0,
  bitDepth: 24,
  formatLabel: 'WAV',
  peaks: [
    [-0.5, 0.5],
    [-0.4, 0.4],
  ],
}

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

describe('TitleBar SSR smoke', () => {
  it('renders audio specs as a single quiet caption instead of boxed chips', () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <TitleBar
          audio={SAMPLE_AUDIO}
          onOpenFile={vi.fn()}
          onClearFile={vi.fn()}
          onShowHelp={vi.fn()}
        />
      </I18nProvider>,
    )

    expect(html).toContain('midnight-pulse.wav')
    expect(html).toContain('44.1 kHz · 24-bit · Stereo')
    expect(html).toContain('class="titlebar-specs"')
    expect(html).toContain('titlebar-help-btn')
    expect(html).toContain('aria-label="Keyboard shortcuts"')
    expect(html).not.toContain('titlebar-chips')
  })
})

describe('ShortcutsDialog SSR smoke', () => {
  it('lists every global shortcut with localized descriptions', () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <ShortcutsDialog onClose={vi.fn()} />
      </I18nProvider>,
    )

    const mod = isMacPlatform() ? 'Cmd' : 'Ctrl'
    expect(html).toContain('Keyboard shortcuts')
    expect(html).toContain('Play / Pause the loop')
    expect(html).toContain('Select ranked loop candidate')
    expect(html).toContain(`${mod}+O`)
    expect(html).toContain(`${mod}+S`)
    expect(html).toContain('Shift+Wheel')
    expect(html).toContain('shortcuts-list')
    expect(html).toContain('aria-modal="true"')
  })

  it('renders Russian shortcut descriptions', async () => {
    await preloadLocale('ru')
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="ru">
        <ShortcutsDialog onClose={vi.fn()} />
      </I18nProvider>,
    )

    expect(html).toContain('Горячие клавиши')
    expect(html).toContain('Прослушать стык (за 2.5 с до склейки)')
  })
})

describe('CandidateSidebar SSR smoke', () => {
  it('renders AnalysisMode buttons, odd-meter 7/8, compact quality badge, vocal warning, and inline refresh when results exist', () => {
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
    expect(html).toContain('92%')
    expect(html).toContain('4 bars')
    expect(html).toContain('1150 ms')
    expect(html).toContain('Cuts vocal')
    expect(html).toContain('aria-label="Re-analyze loops"')
    expect(html).not.toContain('Find loops')
    expect(html).toContain('Track type')
    expect(html).toContain('Overall loop match: 92%')
    expect(html).not.toContain('diag-grid')
    expect(html).not.toContain('Melody')
    expect(html).not.toContain('Sound')
  })

  it('shows primary Find loops CTA when no candidates exist yet', () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <CandidateSidebar
          candidates={[]}
          selectedId={null}
          analyzing={false}
          progress={0}
          progressStage=""
          bpm={null}
          beatsPerBar={null}
          analysisMode="auto"
          regime={null}
          onChangeAnalysisMode={vi.fn()}
          onAnalyze={vi.fn()}
          onCancelAnalysis={vi.fn()}
          onSelectCandidate={vi.fn()}
        />
      </I18nProvider>,
    )

    expect(html).toContain('Find loops')
    expect(html).not.toContain('aria-label="Re-analyze loops"')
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
  it('shows single human-friendly quality pill, crossfade/blend controls, and keeps fine-tune collapsed by default', () => {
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
    expect(html).toContain('Seamless')
    expect(html).toContain('89%')
    expect(html).toContain('title="Match 91% · Smoothness 88%"')
    expect(html).toContain('Cuts vocal')
    expect(html).toContain('Linear')
    expect(html).toContain('Smooth')
    expect(html).toContain('Best for vocals and ambient textures')
    expect(html).toContain('Fine-tune')
    expect(html).toContain('aria-expanded="false"')
    expect(html).not.toContain('id="seam-fine-tune-panel"')
    expect(html).not.toContain('nudge-group')
  })

  it('reveals Start and End millisecond nudge and snap controls when fine-tune is open', () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <SeamInspector
          preview={null}
          seamMetrics={{ ...SAMPLE_CANDIDATE.seamMetrics, vocalCutRisk: 0.05 }}
          start={2.0}
          end={3.0}
          duration={10}
          crossfadeMs={40}
          curve="constantGain"
          defaultFineTuneOpen={true}
          onChangeStart={vi.fn()}
          onChangeEnd={vi.fn()}
          onSnapBoundary={vi.fn()}
          onChangeCrossfade={vi.fn()}
          onChangeCurve={vi.fn()}
        />
      </I18nProvider>,
    )

    expect(html).toContain('max="450"')
    expect(html).toContain('—')
    expect(html).not.toContain('Cuts vocal')
    expect(html).toContain('aria-expanded="true"')
    expect(html).toContain('id="seam-fine-tune-panel"')
    expect(html).toContain('0:02.000')
    expect(html).toContain('0:03.000')
    expect(html).toContain('Fine-adjust start')
    expect(html).toContain('Fine-adjust end')
    expect(html).toContain('nudge-unit')
    expect(html).toContain('Align start to quiet point')
    expect(html).toContain('role="img"')
  })
})

describe('WaveformCanvas SSR smoke', () => {
  function WaveformHarness({ regime }: { regime: 'metered' | 'beatlessContinuous' }) {
    const [playheadStore] = useState(() => createPlayheadStore(0, 0))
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
          playheadStore={playheadStore}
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

  it('hides Fit track at 1.0x zoom and disables Beats toggle on beatlessContinuous', () => {
    const beatlessHtml = renderToStaticMarkup(<WaveformHarness regime="beatlessContinuous" />)
    expect(beatlessHtml).not.toContain('Fit track')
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
    audioAvailable = true,
    audioError = null,
    statusText = '',
  }: {
    exportMode: ExportMode
    exporting?: boolean
    defaultExportMenuOpen?: boolean
    start?: number
    audioAvailable?: boolean
    audioError?: string | null
    statusText?: string
  }) {
    const [playheadStore] = useState(() => createPlayheadStore(2.0, 0.5))
    return (
      <I18nProvider initialLocale="en">
        <TransportBar
          isPlaying={false}
          audioAvailable={audioAvailable}
          audioError={audioError}
          playheadStore={playheadStore}
          start={start}
          end={9.0}
          loopDuration={8.0}
          volume={0.85}
          muted={false}
          exportMode={exportMode}
          exportFormat="pcm24"
          exporting={exporting}
          disabled={false}
          statusText={statusText}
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

  it('renders compact export settings trigger and popover with plain-language hints and quiet volume tooltip', () => {
    const closedHtml = renderToStaticMarkup(<TransportHarness exportMode="taggedWav" />)
    expect(closedHtml).toContain('aria-label="Export settings"')
    expect(closedHtml).toContain('1 file + tags')
    expect(closedHtml).toContain('24-bit')
    expect(closedHtml).toContain('aria-valuetext="85%"')
    expect(closedHtml).not.toContain('transport-volume-value')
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

  it('surfaces audioError details when audio output is unavailable', () => {
    const detailedHtml = renderToStaticMarkup(
      <TransportHarness
        exportMode="loopOnly"
        audioAvailable={false}
        audioError="WASAPI device unplugged"
      />,
    )
    expect(detailedHtml).toContain('Audio output device unavailable: WASAPI device unplugged')
    expect(detailedHtml).toContain('title="Audio output device unavailable: WASAPI device unplugged"')

    const genericHtml = renderToStaticMarkup(
      <TransportHarness exportMode="loopOnly" audioAvailable={false} audioError={null} />,
    )
    expect(genericHtml).toContain('Audio output device unavailable')
    expect(genericHtml).not.toContain('Audio output device unavailable:')
  })

  it('announces transport status and audio warnings via a polite atomic status live region', () => {
    render(<TransportHarness exportMode="loopOnly" statusText="Saved: loop.wav" />)
    const statusEl = screen.getByRole('status')
    expect(statusEl.textContent).toBe('Saved: loop.wav')
    expect(statusEl.getAttribute('aria-live')).toBe('polite')
    expect(statusEl.getAttribute('aria-atomic')).toBe('true')

    cleanup()

    render(
      <TransportHarness
        exportMode="loopOnly"
        audioAvailable={false}
        audioError="Device disconnected"
      />,
    )
    const warnEl = screen.getByRole('status')
    expect(warnEl.textContent).toContain('Device disconnected')
    expect(warnEl.getAttribute('aria-live')).toBe('polite')
    expect(warnEl.getAttribute('aria-atomic')).toBe('true')
  })

  it('supports arrow-key navigation and focus movement across export radio groups', () => {
    function InteractiveTransport() {
      const [playheadStore] = useState(() => createPlayheadStore(2.0, 0.5))
      const [mode, setMode] = useState<ExportMode>('loopOnly')
      const [format, setFormat] = useState<WavFormat>('pcm24')
      return (
        <I18nProvider initialLocale="en">
          <TransportBar
            isPlaying={false}
            audioAvailable={true}
            playheadStore={playheadStore}
            start={1.0}
            end={9.0}
            loopDuration={8.0}
            volume={0.85}
            muted={false}
            exportMode={mode}
            exportFormat={format}
            exporting={false}
            disabled={false}
            statusText=""
            defaultExportMenuOpen={true}
            onTogglePlay={vi.fn()}
            onAuditionSeam={vi.fn()}
            onSeek={vi.fn()}
            onChangeVolume={vi.fn()}
            onToggleMute={vi.fn()}
            onChangeExportMode={setMode}
            onChangeExportFormat={setFormat}
            onExport={vi.fn()}
          />
        </I18nProvider>
      )
    }

    render(<InteractiveTransport />)
    const loopOnlyRadio = screen.getByRole('radio', { name: /Loop only/i })
    const taggedRadio = screen.getByRole('radio', { name: /Intro \+ Loop \(1 tagged file\)/i })
    loopOnlyRadio.focus()
    fireEvent.keyDown(loopOnlyRadio, { key: 'ArrowDown' })
    expect(taggedRadio.getAttribute('aria-checked')).toBe('true')
    expect(document.activeElement).toBe(taggedRadio)

    const pcm24Radio = screen.getByRole('radio', { name: '24-bit' })
    const float32Radio = screen.getByRole('radio', { name: '32-bit float' })
    pcm24Radio.focus()
    fireEvent.keyDown(pcm24Radio, { key: 'ArrowRight' })
    expect(float32Radio.getAttribute('aria-checked')).toBe('true')
    expect(document.activeElement).toBe(float32Radio)
  })
})

describe('computeCrossfadeGuideGain', () => {
  it('uses Hann raised-cosine S-curve for constantGain and quarter-sine/cosine for equalPower', () => {
    expect(computeCrossfadeGuideGain(0, 'constantGain', true)).toBeCloseTo(0, 6)
    expect(computeCrossfadeGuideGain(0, 'constantGain', false)).toBeCloseTo(1, 6)
    expect(computeCrossfadeGuideGain(0.5, 'constantGain', true)).toBeCloseTo(0.5, 6)
    expect(computeCrossfadeGuideGain(0.5, 'constantGain', false)).toBeCloseTo(0.5, 6)
    expect(computeCrossfadeGuideGain(1, 'constantGain', true)).toBeCloseTo(1, 6)
    expect(computeCrossfadeGuideGain(1, 'constantGain', false)).toBeCloseTo(0, 6)

    const quarterIn = computeCrossfadeGuideGain(0.25, 'constantGain', true)
    const quarterOut = computeCrossfadeGuideGain(0.25, 'constantGain', false)
    expect(quarterIn).toBeCloseTo(0.5 - 0.5 * Math.cos(0.25 * Math.PI), 6)
    expect(quarterIn).toBeLessThan(0.25)
    expect(quarterIn + quarterOut).toBeCloseTo(1, 6)

    const epIn = computeCrossfadeGuideGain(0.3, 'equalPower', true)
    const epOut = computeCrossfadeGuideGain(0.3, 'equalPower', false)
    expect(epIn).toBeCloseTo(Math.sin(0.3 * Math.PI * 0.5), 6)
    expect(epOut).toBeCloseTo(Math.cos(0.3 * Math.PI * 0.5), 6)
    expect(epIn * epIn + epOut * epOut).toBeCloseTo(1, 6)
  })
})

describe('WaveformCanvas panbar keyboard navigation and ConfirmDialog non-danger focus', () => {
  it('pans zoomed waveform scrollbar via ArrowRight and ArrowLeft', () => {
    function InteractiveWaveform() {
      const [playheadStore] = useState(() => createPlayheadStore(0, 0))
      return (
        <I18nProvider initialLocale="en">
          <WaveformCanvas
            peaks={[
              [-0.5, 0.5],
              [-0.4, 0.4],
            ]}
            duration={20}
            start={2}
            end={10}
            crossfadeMs={40}
            playheadStore={playheadStore}
            beatTimes={[0.5, 1.0, 1.5, 2.0]}
            regime="metered"
            showBeats={true}
            onChangeBounds={vi.fn()}
            onSeek={vi.fn()}
            onToggleBeats={vi.fn()}
          />
        </I18nProvider>
      )
    }

    render(<InteractiveWaveform />)
    fireEvent.click(screen.getByRole('button', { name: 'Zoom in' }))
    fireEvent.click(screen.getByRole('button', { name: 'Zoom in' }))

    const panbar = screen.getByRole('scrollbar', { name: 'Waveform navigation' })
    expect(panbar.tabIndex).toBe(0)
    const initialVal = Number(panbar.getAttribute('aria-valuenow'))
    expect(initialVal).toBe(50)
    fireEvent.keyDown(panbar, { key: 'Home' })
    expect(Number(panbar.getAttribute('aria-valuenow'))).toBe(0)
    fireEvent.keyDown(panbar, { key: 'ArrowRight' })
    const movedRightVal = Number(panbar.getAttribute('aria-valuenow'))
    expect(movedRightVal).toBeGreaterThan(0)

    // Panning to the far right scales aria-valuenow all the way to 100.
    for (let i = 0; i < 6; i += 1) {
      fireEvent.keyDown(panbar, { key: 'PageDown' })
    }
    expect(Number(panbar.getAttribute('aria-valuenow'))).toBe(100)

    fireEvent.keyDown(panbar, { key: 'ArrowLeft' })
    expect(Number(panbar.getAttribute('aria-valuenow'))).toBeLessThan(100)

    expect(screen.getByRole('img', { name: 'Track waveform' })).toBeTruthy()
  })

  it('moves focus into Export popover on open, stops Escape propagation, and closes on outside focusout', () => {
    function PopoverHarness() {
      const [playheadStore] = useState(() => createPlayheadStore(2.0, 0.5))
      return (
        <I18nProvider initialLocale="en">
          <button type="button">Outside target</button>
          <TransportBar
            isPlaying={false}
            audioAvailable={true}
            playheadStore={playheadStore}
            start={1.0}
            end={9.0}
            loopDuration={8.0}
            volume={0.85}
            muted={false}
            exportMode="taggedWav"
            exportFormat="pcm24"
            exporting={false}
            disabled={false}
            statusText=""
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

    render(<PopoverHarness />)
    const trigger = screen.getByRole('button', { name: 'Export settings' })
    const outsideBtn = screen.getByRole('button', { name: 'Outside target' })

    fireEvent.click(trigger)
    const activeRadio = screen.getByRole('radio', { name: /Intro \+ Loop \(1 tagged file\)/i })
    expect(document.activeElement).toBe(activeRadio)

    const escapeEvent = new KeyboardEvent('keydown', {
      key: 'Escape',
      code: 'Escape',
      bubbles: true,
      cancelable: true,
    })
    const stopPropSpy = vi.spyOn(escapeEvent, 'stopPropagation')
    act(() => {
      window.dispatchEvent(escapeEvent)
    })
    expect(stopPropSpy).toHaveBeenCalled()
    expect(screen.queryByRole('dialog', { name: 'Export options' })).toBeNull()
    expect(document.activeElement).toBe(trigger)

    // Re-open and move focus outside the export wrapper -> closes popover cleanly.
    fireEvent.click(trigger)
    const reopenedRadio = screen.getByRole('radio', { name: /Intro \+ Loop \(1 tagged file\)/i })
    expect(screen.getByRole('dialog', { name: 'Export options' })).toBeTruthy()
    fireEvent.blur(reopenedRadio, { relatedTarget: outsideBtn })
    expect(screen.queryByRole('dialog', { name: 'Export options' })).toBeNull()
  })

  it('exposes accessible canvas role/label on TrimModal and progressbar label on CandidateSidebar', () => {
    const playheadStore = createPlayheadStore(0, 0)
    const trimHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <TrimModal
          pending={SAMPLE_AUDIO}
          isPlaying={false}
          playheadStore={playheadStore}
          volume={0.85}
          muted={false}
          onChangeVolume={vi.fn()}
          onToggleMute={vi.fn()}
          onPlayPreview={vi.fn()}
          onPausePreview={vi.fn()}
          onSeekPreview={vi.fn()}
          onCancel={vi.fn()}
          onConfirm={vi.fn()}
        />
      </I18nProvider>,
    )
    expect(trimHtml).toContain('role="img"')
    expect(trimHtml).toContain('aria-label="Source file trim waveform"')

    const sidebarHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <CandidateSidebar
          candidates={[]}
          selectedId={null}
          analyzing={true}
          progress={0.42}
          progressStage="features"
          bpm={null}
          beatsPerBar={null}
          analysisMode="auto"
          regime={null}
          onChangeAnalysisMode={vi.fn()}
          onAnalyze={vi.fn()}
          onCancelAnalysis={vi.fn()}
          onSelectCandidate={vi.fn()}
        />
      </I18nProvider>,
    )
    expect(sidebarHtml).toContain('aria-label="Seam analysis progress"')
    expect(sidebarHtml).toContain('class="analysis-progress-stage" role="status" aria-live="polite"')
  })

  it('focuses Confirm button initially when danger is false on ConfirmDialog', () => {
    render(
      <I18nProvider initialLocale="en">
        <ConfirmDialog
          title="Open a new file?"
          description="Replace current track"
          confirmLabel="Open new file"
          danger={false}
          onConfirm={vi.fn()}
          onCancel={vi.fn()}
        />
      </I18nProvider>,
    )
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Open new file' }))
  })
})

describe('Studio Mode, Full-Track Loop & TransitionWorkspace SSR and interaction tests', () => {
  const SAMPLE_AUDIO_B: AudioSummary = {
    ...SAMPLE_AUDIO,
    fileName: 'neon-horizon.wav',
    filePath: 'C:/audio/neon-horizon.wav',
    duration: 32.0,
  }

  const SAMPLE_TRANSITION_ANALYSIS: TransitionAnalysisResult = {
    bpmA: 124.0,
    bpmB: 126.0,
    keyA: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
    keyB: { tonic: 9, mode: 'minor', label: 'Am', camelot: '8A', confidence: 0.9 },
    camelotDistance: 0,
    recommendedPitchShiftB: 0,
    durationASec: 24.0,
    durationBSec: 32.0,
    beatTimesA: Array.from({ length: 48 }, (_, i) => i * 0.5),
    beatTimesB: Array.from({ length: 64 }, (_, i) => i * 0.5),
    candidates: [
      {
        id: 1,
        exitASec: 18.0,
        entryBSec: 4.0,
        overlapSec: 7.74,
        overlapBars: 8,
        style: 'eqBassSwap',
        targetBpm: 125.0,
        speedRatioB: 0.99,
        pitchShiftB: 0,
        confidence: 91,
        harmonicCompatibility: 1.0,
        camelotDistance: 0,
        vocalClashRisk: 0.12,
        tempoMatchScore: 0.96,
      },
    ],
  }

  const SAMPLE_TRANSITION_PREVIEW: TransitionPreviewData = {
    curveALow: [1, 0.5, 0],
    curveBLow: [0, 0.5, 1],
    curveAMidHigh: [1, 0.6, 0],
    curveBMidHigh: [0, 0.4, 1],
    transitionStartSec: 18.0,
    transitionEndSec: 24.0,
    totalDurationSec: 46.0,
    loudnessGainBDb: -0.8,
  }

  it('renders TitleBar mode switcher (Loop & Transition only) and CandidateSidebar Full-Track controls', () => {
    const titleHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <TitleBar
          audio={SAMPLE_AUDIO}
          studioMode="transition"
          onChangeStudioMode={vi.fn()}
          onOpenFile={vi.fn()}
          onClearFile={vi.fn()}
          onShowHelp={vi.fn()}
        />
      </I18nProvider>,
    )
    expect(titleHtml).toContain('Loop')
    expect(titleHtml).toContain('Transition')
    expect(titleHtml).not.toContain('Mashup')
    expect(titleHtml).toContain('aria-label="Studio mode"')

    const fullTrackHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <CandidateSidebar
          candidates={[]}
          selectedId={null}
          analyzing={false}
          progress={0}
          progressStage=""
          bpm={null}
          beatsPerBar={null}
          analysisMode="auto"
          regime={null}
          loopScope="fullTrack"
          fullLoopStrategy="tailFoldback"
          fullLoopMicroStretch={true}
          onChangeLoopScope={vi.fn()}
          onChangeFullLoopStrategy={vi.fn()}
          onChangeFullLoopMicroStretch={vi.fn()}
          onChangeAnalysisMode={vi.fn()}
          onAnalyze={vi.fn()}
          onCancelAnalysis={vi.fn()}
          onSelectCandidate={vi.fn()}
        />
      </I18nProvider>,
    )
    expect(fullTrackHtml).toContain('Section')
    expect(fullTrackHtml).toContain('Full track')
    expect(fullTrackHtml).toContain('Edge wrap')
    expect(fullTrackHtml).toContain('Reverb tail')
    expect(fullTrackHtml).toContain('Rhythm lock')
    expect(fullTrackHtml).toContain('Analyze full track')
  })

  it('renders TransitionWorkspace with Spotify-Mix presets, 2/4/8/16 bars, BPM/Camelot header badge, and Cue nudge controls', () => {
    const playheadStore = createPlayheadStore(0, 0)
    const emptyHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <TransitionWorkspace
          audioA={SAMPLE_AUDIO}
          audioB={null}
          isLoadingTrackA={false}
          isLoadingTrackB={false}
          trackBError={null}
          config={{
            style: 'eqBassSwap',
            overlapBars: 8,
            enableKeyMatch: true,
            enableTempoRamp: true,
            maxTempoStretchPct: 8,
          }}
          analysis={null}
          selectedId={null}
          pitchShiftB={0}
          preview={null}
          analyzing={false}
          rendering={false}
          progress={0}
          progressStage=""
          playheadStore={playheadStore}
          onSeek={vi.fn()}
          onLoadTrackA={vi.fn()}
          onLoadTrackB={vi.fn()}
          onClearTrackB={vi.fn()}
          onSwapTracks={vi.fn()}
          onAnalyze={vi.fn()}
          onCancelAnalysis={vi.fn()}
          onSelectCandidate={vi.fn()}
          onChangeStyle={vi.fn()}
          onChangeOverlapBars={vi.fn()}
          onToggleKeyMatch={vi.fn()}
          onToggleTempoRamp={vi.fn()}
          onChangePitchB={vi.fn()}
        />
      </I18nProvider>,
    )
    expect(emptyHtml).toContain('Open Track B')
    expect(emptyHtml).toContain('Find transitions')
    expect(emptyHtml).toContain('Replace Track A')

    const loadedHtml = renderToStaticMarkup(
      <I18nProvider initialLocale="en">
        <TransitionWorkspace
          audioA={SAMPLE_AUDIO}
          audioB={SAMPLE_AUDIO_B}
          isLoadingTrackA={false}
          isLoadingTrackB={false}
          trackBError={null}
          config={{
            style: 'eqBassSwap',
            overlapBars: 8,
            enableKeyMatch: true,
            enableTempoRamp: true,
            maxTempoStretchPct: 8,
          }}
          analysis={SAMPLE_TRANSITION_ANALYSIS}
          selectedId={1}
          exitASec={18.0}
          entryBSec={4.0}
          pitchShiftB={0}
          preview={SAMPLE_TRANSITION_PREVIEW}
          analyzing={false}
          rendering={false}
          progress={0}
          progressStage=""
          playheadStore={playheadStore}
          onSeek={vi.fn()}
          onLoadTrackA={vi.fn()}
          onLoadTrackB={vi.fn()}
          onClearTrackB={vi.fn()}
          onSwapTracks={vi.fn()}
          onAnalyze={vi.fn()}
          onCancelAnalysis={vi.fn()}
          onSelectCandidate={vi.fn()}
          onChangeStyle={vi.fn()}
          onChangeOverlapBars={vi.fn()}
          onToggleKeyMatch={vi.fn()}
          onToggleTempoRamp={vi.fn()}
          onChangePitchB={vi.fn()}
        />
      </I18nProvider>,
    )
    expect(loadedHtml).toContain('neon-horizon.wav')
    expect(loadedHtml).toContain('Blend')
    expect(loadedHtml).toContain('Fade')
    expect(loadedHtml).toContain('Rise')
    expect(loadedHtml).toContain('Echo')
    expect(loadedHtml).toContain('124 BPM · 8A → 126 BPM · 8A')
    expect(loadedHtml).toContain('124.0 BPM · Am (8A)')
    expect(loadedHtml).toContain('91%')
    expect(loadedHtml).toContain('8 bars')
    expect(loadedHtml).toContain('Vocal space')
    expect(loadedHtml).toContain('Replace Track A')
    expect(loadedHtml).toContain('Replace Track B')
    expect(loadedHtml).toContain('Swap A ↔ B')
    expect(loadedHtml).toContain('aria-label="Track A cue-out point"')
    expect(loadedHtml).toContain('aria-label="Track B cue-in point"')
    expect(loadedHtml).toContain('mix-deck-overlay')
    expect(loadedHtml).toContain('is-seekable')
  })

  it('supports dragging Deck A cue-out handle with beat snapping while keeping click-to-seek elsewhere', () => {
    const playheadStore = createPlayheadStore(0, 0)
    const onSeek = vi.fn()
    const onPreviewExitA = vi.fn()
    const onCommitExitA = vi.fn()

    render(
      <I18nProvider initialLocale="en">
        <TransitionWorkspace
          audioA={SAMPLE_AUDIO}
          audioB={SAMPLE_AUDIO_B}
          isLoadingTrackA={false}
          isLoadingTrackB={false}
          trackBError={null}
          config={{
            style: 'eqBassSwap',
            overlapBars: 8,
            enableKeyMatch: true,
            enableTempoRamp: true,
            maxTempoStretchPct: 8,
          }}
          analysis={SAMPLE_TRANSITION_ANALYSIS}
          selectedId={1}
          exitASec={18.0}
          entryBSec={4.0}
          pitchShiftB={0}
          preview={SAMPLE_TRANSITION_PREVIEW}
          analyzing={false}
          rendering={false}
          progress={0}
          progressStage=""
          playheadStore={playheadStore}
          onSeek={onSeek}
          onLoadTrackA={vi.fn()}
          onLoadTrackB={vi.fn()}
          onClearTrackB={vi.fn()}
          onSwapTracks={vi.fn()}
          onAnalyze={vi.fn()}
          onCancelAnalysis={vi.fn()}
          onSelectCandidate={vi.fn()}
          onPreviewExitA={onPreviewExitA}
          onCommitExitA={onCommitExitA}
          onChangeStyle={vi.fn()}
          onChangeOverlapBars={vi.fn()}
          onToggleKeyMatch={vi.fn()}
          onToggleTempoRamp={vi.fn()}
          onChangePitchB={vi.fn()}
        />
      </I18nProvider>,
    )

    const deckACanvas = screen.getByRole('img', { name: 'Track A waveform with exit point' })
    const deckAWrap = deckACanvas.parentElement as HTMLDivElement
    Object.defineProperty(deckAWrap, 'getBoundingClientRect', {
      value: () => ({
        left: 0,
        top: 0,
        right: 260,
        bottom: 80,
        width: 260,
        height: 80,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }),
    })
    deckAWrap.setPointerCapture = vi.fn()
    deckAWrap.releasePointerCapture = vi.fn()
    deckAWrap.hasPointerCapture = vi.fn(() => true)

    // padX = 10, plotW = 240, duration = 24 s => 10 px per second.
    // Marker is at 18 s => x = 10 + 180 = 190 px.
    // Click far away at x = 60 px (5 s) => seeks without dragging cue!
    fireEvent.pointerDown(deckAWrap, { button: 0, pointerId: 1, clientX: 60, clientY: 40 })
    fireEvent.pointerUp(deckAWrap, { button: 0, pointerId: 1, clientX: 60, clientY: 40 })
    expect(onSeek).toHaveBeenCalledWith(5)
    expect(onCommitExitA).not.toHaveBeenCalled()

    // Grab near marker at x = 192 px, drag to x = 153 px (~14.1 s -> snaps to 14.0 s beat), release => commits once!
    onSeek.mockClear()
    fireEvent.pointerDown(deckAWrap, { button: 0, pointerId: 2, clientX: 192, clientY: 40 })
    fireEvent.pointerMove(deckAWrap, {
      button: 0,
      buttons: 1,
      pointerId: 2,
      pointerType: 'mouse',
      clientX: 153,
      clientY: 40,
    })
    fireEvent.pointerUp(deckAWrap, { button: 0, pointerId: 2, clientX: 153, clientY: 40 })
    expect(onSeek).not.toHaveBeenCalled()
    expect(onPreviewExitA).toHaveBeenCalledWith(14)
    expect(onCommitExitA).toHaveBeenCalledTimes(1)
    expect(onCommitExitA).toHaveBeenCalledWith(14)
  })

  it('switches locales dynamically in I18nProvider and coalesces waveform handle drags via rAF with synchronous pointerup flush', async () => {
    function LocaleProbe() {
      const { locale, setLocale, t } = useI18n()
      return (
        <div>
          <span data-testid="locale-code">{locale}</span>
          <span data-testid="locale-title">{t.helpDialogTitle}</span>
          <button type="button" onClick={() => setLocale('de')}>
            Switch DE
          </button>
        </div>
      )
    }

    render(
      <I18nProvider initialLocale="en">
        <LocaleProbe />
      </I18nProvider>,
    )
    expect(screen.getByTestId('locale-title').textContent).toBe('Keyboard shortcuts')
    fireEvent.click(screen.getByRole('button', { name: 'Switch DE' }))
    expect(await screen.findByText('Tastaturkürzel')).toBeTruthy()
    expect(screen.getByTestId('locale-code').textContent).toBe('de')

    cleanup()

    const onChangeBounds = vi.fn()
    const onCommitBounds = vi.fn()
    const playheadStore = createPlayheadStore(0, 0)
    const rafQueue: FrameRequestCallback[] = []
    const rafSpy = vi
      .spyOn(window, 'requestAnimationFrame')
      .mockImplementation((cb: FrameRequestCallback) => {
        rafQueue.push(cb)
        return rafQueue.length
      })
    const cancelSpy = vi.spyOn(window, 'cancelAnimationFrame').mockImplementation(() => undefined)

    try {
      const { container } = render(
        <I18nProvider initialLocale="en">
          <WaveformCanvas
            peaks={[
              [-0.5, 0.5],
              [-0.4, 0.4],
            ]}
            duration={20}
            start={2}
            end={10}
            crossfadeMs={40}
            playheadStore={playheadStore}
            beatTimes={[]}
            regime="metered"
            showBeats={false}
            onChangeBounds={onChangeBounds}
            onCommitBounds={onCommitBounds}
            onSeek={vi.fn()}
            onToggleBeats={vi.fn()}
          />
        </I18nProvider>,
      )

      const stage = container.querySelector('.waveform-stage') as HTMLDivElement
      vi.spyOn(stage, 'getBoundingClientRect').mockReturnValue({
        x: 0,
        y: 0,
        left: 0,
        top: 0,
        right: 424,
        bottom: 240,
        width: 424,
        height: 240,
        toJSON: () => ({}),
      } as DOMRect)
      stage.setPointerCapture = vi.fn()
      stage.hasPointerCapture = vi.fn(() => true)
      stage.releasePointerCapture = vi.fn()

      // 424 px wide minus 24 px padding => 400 px for 20 s (20 px/s). Start handle at 2 s => x = 52 px.
      fireEvent.pointerDown(stage, { button: 0, pointerId: 1, clientX: 52, clientY: 80 })
      fireEvent.pointerMove(stage, { pointerId: 1, clientX: 72, clientY: 80 })
      fireEvent.pointerMove(stage, { pointerId: 1, clientX: 92, clientY: 80 })
      fireEvent.pointerMove(stage, { pointerId: 1, clientX: 112, clientY: 80 })

      // All 3 rapid pointermove events are coalesced before the animation frame fires.
      expect(onChangeBounds).not.toHaveBeenCalled()

      // pointerup cancels pending rAF and commits the final position (x = 112 -> 5 s) synchronously.
      fireEvent.pointerUp(stage, { pointerId: 1, clientX: 112, clientY: 80 })
      expect(onCommitBounds).toHaveBeenCalledTimes(1)
      expect(onCommitBounds).toHaveBeenCalledWith(5, 10)
    } finally {
      rafSpy.mockRestore()
      cancelSpy.mockRestore()
    }
  })
})
