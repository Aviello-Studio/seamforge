import { memo, useMemo } from 'react'
import { ArrowUpDown } from 'lucide-react'
import type { AudioSummary, TransitionAnalysisResult, TransitionPreviewData } from '../api/types'
import { formatTime } from '../lib/format'
import { interpolate, useI18n } from '../lib/i18n'
import type { TransitionTimeline } from '../lib/mixTimeline'
import type { PlayheadStore } from '../lib/playheadStore'
import { CompactDeckRow, TrackBEmptyCard } from './MixDeckPanel'

export interface TransitionDecksPanelProps {
  audioA: AudioSummary
  audioB: AudioSummary | null
  isLoadingTrackB: boolean
  trackBError: string | null
  analysis: TransitionAnalysisResult | null
  hasSelection: boolean
  preview: TransitionPreviewData | null
  timeline: TransitionTimeline
  beatTimesA: readonly number[]
  beatTimesB: readonly number[]
  playheadStore: PlayheadStore
  canSeek: boolean
  canDragCues: boolean
  deckActionsDisabled: boolean
  getDeckAPlayheadSec: (mixPosSec: number) => number | null
  getDeckBPlayheadSec: (mixPosSec: number) => number | null
  onSeekDeckA: (deckSec: number) => void
  onSeekDeckB: (deckSec: number) => void
  onPreviewExitA?: (sec: number) => void
  onPreviewEntryB?: (sec: number) => void
  onCommitExitA?: (sec: number) => void
  onCommitEntryB?: (sec: number) => void
  onDraggingDeckAChange: (dragging: boolean) => void
  onLoadTrackA: () => void
  onLoadTrackB: () => void
  onClearTrackB: () => void
  onSwapTracks: () => void
}

export const TransitionDecksPanel = memo(function TransitionDecksPanel({
  audioA,
  audioB,
  isLoadingTrackB,
  trackBError,
  analysis,
  hasSelection,
  preview,
  timeline,
  beatTimesA,
  beatTimesB,
  playheadStore,
  canSeek,
  canDragCues,
  deckActionsDisabled,
  getDeckAPlayheadSec,
  getDeckBPlayheadSec,
  onSeekDeckA,
  onSeekDeckB,
  onPreviewExitA,
  onPreviewEntryB,
  onCommitExitA,
  onCommitEntryB,
  onDraggingDeckAChange,
  onLoadTrackA,
  onLoadTrackB,
  onClearTrackB,
  onSwapTracks,
}: TransitionDecksPanelProps) {
  const { t } = useI18n()

  const headerCompat = useMemo(() => {
    if (!analysis) return null
    const partA = `${analysis.bpmA && analysis.bpmA > 0 ? `${Math.round(analysis.bpmA)} BPM` : t.mixBpmUnknown} · ${analysis.keyA.camelot}`
    const partB = `${analysis.bpmB && analysis.bpmB > 0 ? `${Math.round(analysis.bpmB)} BPM` : t.mixBpmUnknown} · ${analysis.keyB.camelot}`
    const tone = analysis.camelotDistance <= 1 ? 'is-good' : 'is-mid'
    const title =
      analysis.camelotDistance === 0
        ? t.mixCompatibilityExact
        : analysis.camelotDistance === 1
          ? t.mixCompatibilityClose
          : analysis.recommendedPitchShiftB !== 0
            ? interpolate(t.mixCompatibilityShift, {
                semi:
                  analysis.recommendedPitchShiftB > 0
                    ? `+${analysis.recommendedPitchShiftB}`
                    : `${analysis.recommendedPitchShiftB}`,
              })
            : `${analysis.keyA.label} → ${analysis.keyB.label}`
    return { text: `${partA} → ${partB}`, tone, title }
  }, [analysis, t])

  const fadeZoneA = useMemo(
    () =>
      hasSelection && timeline.ovA > 0
        ? {
            startSec: timeline.exitA,
            endSec: Math.min(audioA.duration, timeline.exitA + timeline.ovA),
            color: 'rgba(232, 157, 62, 0.16)',
          }
        : null,
    [audioA.duration, hasSelection, timeline.exitA, timeline.ovA],
  )

  const fadeZoneB = useMemo(
    () =>
      audioB && hasSelection && timeline.ovB > 0
        ? {
            startSec: timeline.entryB,
            endSec: Math.min(audioB.duration, timeline.entryB + timeline.ovB),
            color: 'rgba(75, 196, 139, 0.16)',
          }
        : null,
    [audioB, hasSelection, timeline.entryB, timeline.ovB],
  )

  return (
    <section className="panel mix-decks-panel" aria-label={t.transitionDecksTitle}>
      <div className="panel-header">
        <h2 className="panel-title">{t.transitionDecksTitle}</h2>
        <div className="mix-header-meta">
          {headerCompat && (
            <span className={`mix-header-compat ${headerCompat.tone}`} title={headerCompat.title}>
              {headerCompat.text}
            </span>
          )}
          {audioB && (
            <button
              type="button"
              className="btn btn--ghost mix-deck-action-btn mix-swap-btn"
              disabled={deckActionsDisabled}
              title={t.mixSwapTracksTitle}
              onClick={onSwapTracks}
            >
              <ArrowUpDown size={12} strokeWidth={1.85} aria-hidden="true" />
              <span>{t.mixSwapTracks}</span>
            </button>
          )}
          {preview && <span className="chip">{formatTime(preview.totalDurationSec)}</span>}
        </div>
      </div>
      <div className="mix-decks-body">
        <CompactDeckRow
          deckTag="A"
          trackLabel={t.trackALabel}
          audio={audioA}
          waveColor="#56a0e6"
          activeStart={0}
          activeEnd={
            hasSelection ? Math.min(audioA.duration, timeline.exitA + timeline.ovA) : audioA.duration
          }
          markerSec={hasSelection ? timeline.exitA : null}
          markerColor="#e89d3e"
          markerLabel={t.transitionExitLabel}
          beatTimes={beatTimesA}
          fadeZone={fadeZoneA}
          canvasAriaLabel={t.transitionDeckACanvasAria}
          playheadStore={playheadStore}
          getPlayheadSec={getDeckAPlayheadSec}
          onSeekDeck={canSeek ? onSeekDeckA : undefined}
          seekDisabled={!canSeek}
          onDragMarker={onPreviewExitA}
          onCommitMarker={onCommitExitA}
          onDraggingMarkerChange={onDraggingDeckAChange}
          markerDragDisabled={!canDragCues}
          onChangeTrack={onLoadTrackA}
          disabled={deckActionsDisabled}
        />
        {audioB ? (
          <CompactDeckRow
            deckTag="B"
            trackLabel={t.trackBLabel}
            audio={audioB}
            waveColor="#e89d3e"
            activeStart={hasSelection ? timeline.entryB : 0}
            activeEnd={audioB.duration}
            markerSec={hasSelection ? timeline.entryB : null}
            markerColor="#4bc48b"
            markerLabel={t.transitionEntryLabel}
            beatTimes={beatTimesB}
            fadeZone={fadeZoneB}
            canvasAriaLabel={t.transitionDeckBCanvasAria}
            playheadStore={playheadStore}
            getPlayheadSec={getDeckBPlayheadSec}
            onSeekDeck={canSeek ? onSeekDeckB : undefined}
            seekDisabled={!canSeek}
            onDragMarker={onPreviewEntryB}
            onCommitMarker={onCommitEntryB}
            markerDragDisabled={!canDragCues}
            onChangeTrack={onLoadTrackB}
            onClearTrack={onClearTrackB}
            disabled={deckActionsDisabled}
          />
        ) : (
          <TrackBEmptyCard
            isLoading={isLoadingTrackB}
            errorMessage={trackBError}
            onLoadTrackB={onLoadTrackB}
          />
        )}
      </div>
    </section>
  )
})
