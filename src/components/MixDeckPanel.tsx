import { memo, useCallback, useEffect, useRef, useState } from 'react'
import { AlertCircle, FolderOpen, Loader2, Trash2 } from 'lucide-react'
import type { AudioSummary, MusicalKey } from '../api/types'
import { prepareCanvas2d } from '../lib/canvas'
import { useElementSize, useRafCoalesced } from '../lib/dom'
import { formatTime } from '../lib/format'
import { interpolate, useI18n } from '../lib/i18n'
import { drawCompactDeckWaveform } from '../lib/mixCanvasDraw'
import { drawCompactDeckOverlay, MIX_DECK_PAD_X } from '../lib/mixOverlayDraw'
import { type PlayheadStore, usePlayheadSubscription } from '../lib/playheadStore'
import { useDeckPointer } from '../lib/useDeckPointer'

const EMPTY_BEATS: readonly number[] = []

export interface CompactDeckRowProps {
  deckTag: 'A' | 'B'
  trackLabel: string
  audio: AudioSummary
  waveColor: string
  activeStart: number
  activeEnd: number
  markerSec: number | null
  markerColor: string
  markerLabel?: string
  fadeZone?: { startSec: number; endSec: number; color: string } | null
  beatTimes?: readonly number[]
  canvasAriaLabel: string
  playheadStore?: PlayheadStore
  getPlayheadSec?: (mixPosSec: number) => number | null
  onSeekDeck?: (deckSec: number) => void
  seekDisabled?: boolean
  onDragMarker?: (deckSec: number) => void
  onCommitMarker?: (deckSec: number) => void
  onDraggingMarkerChange?: (dragging: boolean) => void
  markerDragDisabled?: boolean
  onChangeTrack?: () => void
  onClearTrack?: () => void
  disabled?: boolean
}

export const CompactDeckRow = memo(function CompactDeckRow({
  deckTag,
  trackLabel,
  audio,
  waveColor,
  activeStart,
  activeEnd,
  markerSec,
  markerColor,
  markerLabel,
  fadeZone = null,
  beatTimes = EMPTY_BEATS,
  canvasAriaLabel,
  playheadStore,
  getPlayheadSec,
  onSeekDeck,
  seekDisabled = false,
  onDragMarker,
  onCommitMarker,
  onDraggingMarkerChange,
  markerDragDisabled = false,
  onChangeTrack,
  onClearTrack,
  disabled = false,
}: CompactDeckRowProps) {
  const { t } = useI18n()
  const wrapRef = useRef<HTMLDivElement | null>(null)
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const overlayRef = useRef<HTMLCanvasElement | null>(null)
  const hoverSecRef = useRef<number | null>(null)
  const [hoverMarker, setHoverMarker] = useState(false)
  const [draggingMarker, setDraggingMarker] = useState(false)
  const size = useElementSize(wrapRef)

  const canSeek = Boolean(onSeekDeck) && !seekDisabled && audio.duration > 0
  const canDragMarker =
    markerSec !== null &&
    Boolean(onDragMarker || onCommitMarker) &&
    !markerDragDisabled &&
    audio.duration > 0
  const replaceAria = deckTag === 'A' ? t.mixChangeTrackAAria : t.mixChangeTrackBAria

  useEffect(() => {
    const ctx = prepareCanvas2d(canvasRef.current, size.width, size.height)
    if (!ctx) return
    drawCompactDeckWaveform(ctx, {
      width: size.width,
      height: size.height,
      peaks: audio.peaks,
      duration: audio.duration,
      activeStart,
      activeEnd,
      markerSec,
      markerColor,
      markerLabel,
      markerDraggable: canDragMarker,
      waveColor,
      fadeZone,
      beatTimes,
      showAllBeats: draggingMarker,
    })
  }, [
    activeEnd,
    activeStart,
    audio.duration,
    audio.peaks,
    beatTimes,
    canDragMarker,
    draggingMarker,
    fadeZone,
    markerColor,
    markerLabel,
    markerSec,
    size,
    waveColor,
  ])

  const drawOverlay = useCallback(() => {
    const ctx = prepareCanvas2d(overlayRef.current, size.width, size.height)
    if (!ctx) return
    const pos = playheadStore ? playheadStore.get().positionSec : 0
    const deckPlayhead = playheadStore && getPlayheadSec ? getPlayheadSec(pos) : null
    const markerHighlight =
      (hoverMarker || draggingMarker) && markerSec !== null
        ? {
            sec: markerSec,
            color: markerColor,
            label: markerLabel,
            draggable: canDragMarker,
          }
        : null
    drawCompactDeckOverlay(ctx, {
      width: size.width,
      height: size.height,
      duration: audio.duration,
      playheadSec: deckPlayhead,
      hoverSec: canSeek && !hoverMarker && !draggingMarker ? hoverSecRef.current : null,
      markerHighlight,
    })
  }, [
    audio.duration,
    canDragMarker,
    canSeek,
    draggingMarker,
    getPlayheadSec,
    hoverMarker,
    markerColor,
    markerLabel,
    markerSec,
    playheadStore,
    size.dpr,
    size.height,
    size.width,
  ])

  const scheduleOverlay = useRafCoalesced(drawOverlay)
  useEffect(() => {
    scheduleOverlay()
  }, [drawOverlay, scheduleOverlay])
  usePlayheadSubscription(playheadStore ?? null, scheduleOverlay)

  const handleDraggingChange = useCallback(
    (next: boolean) => {
      setDraggingMarker(next)
      onDraggingMarkerChange?.(next)
    },
    [onDraggingMarkerChange],
  )

  const pointerHandlers = useDeckPointer({
    duration: audio.duration,
    padX: MIX_DECK_PAD_X,
    canSeek,
    canDragMarker,
    markerSec,
    beatTimes,
    onHoverSeekChange: (val) => {
      hoverSecRef.current = val
      scheduleOverlay()
    },
    onHoverMarkerChange: setHoverMarker,
    onDraggingMarkerChange: handleDraggingChange,
    onSeek: onSeekDeck,
    onDragMarker,
    onCommitMarker,
  })

  const wrapClass = [
    'mix-deck-canvas-wrap',
    canSeek ? 'is-seekable' : '',
    hoverMarker ? 'is-cue-hover' : '',
    draggingMarker ? 'is-cue-dragging' : '',
  ]
    .filter(Boolean)
    .join(' ')

  return (
    <div className={`mix-deck-row mix-deck-row--${deckTag.toLowerCase()}`}>
      <div className="mix-deck-head">
        <div className="mix-deck-identity">
          <span className={`mix-deck-tag mix-deck-tag--${deckTag.toLowerCase()}`}>{deckTag}</span>
          <span className="mix-deck-name" title={audio.fileName}>
            {audio.fileName}
          </span>
          <span className="mix-deck-duration">{formatTime(audio.duration)}</span>
        </div>
        <div className="mix-deck-actions">
          <span className="sr-only">{trackLabel}</span>
          {onChangeTrack && (
            <button
              type="button"
              className="btn btn--ghost mix-deck-action-btn"
              disabled={disabled}
              aria-label={replaceAria}
              title={replaceAria}
              onClick={onChangeTrack}
            >
              <FolderOpen size={12} strokeWidth={1.85} aria-hidden="true" />
              <span>{t.mixChangeTrackB}</span>
            </button>
          )}
          {onClearTrack && (
            <button
              type="button"
              className="btn btn--ghost mix-deck-action-btn mix-deck-clear-btn"
              disabled={disabled}
              onClick={onClearTrack}
              aria-label={t.mixClearTrackB}
              title={t.mixClearTrackB}
            >
              <Trash2 size={12} strokeWidth={1.85} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>
      <div className={wrapClass} ref={wrapRef} {...pointerHandlers}>
        <canvas
          ref={canvasRef}
          className="mix-deck-canvas"
          role="img"
          aria-label={canvasAriaLabel}
        />
        <canvas ref={overlayRef} className="mix-deck-overlay" aria-hidden="true" />
      </div>
    </div>
  )
})

export interface TrackBEmptyCardProps {
  isLoading: boolean
  errorMessage: string | null
  onLoadTrackB: () => void
}

export const TrackBEmptyCard = memo(function TrackBEmptyCard({
  isLoading,
  errorMessage,
  onLoadTrackB,
}: TrackBEmptyCardProps) {
  const { t } = useI18n()
  return (
    <div className="mix-deck-empty">
      <div className="mix-deck-empty-body">
        <span className="mix-deck-tag mix-deck-tag--b">B</span>
        <div className="mix-deck-empty-text">
          <div className="mix-deck-empty-title">{t.mixTrackBEmptyTitle}</div>
          <div className="mix-deck-empty-hint">{t.mixTrackBEmptyHint}</div>
        </div>
        <button
          type="button"
          className="btn btn--primary mix-deck-load-btn"
          disabled={isLoading}
          onClick={onLoadTrackB}
        >
          {isLoading ? (
            <Loader2 size={14} strokeWidth={2} className="is-spinning" aria-hidden="true" />
          ) : (
            <FolderOpen size={14} strokeWidth={1.9} aria-hidden="true" />
          )}
          <span>{isLoading ? t.mixTrackBLoading : t.mixLoadTrackB}</span>
        </button>
      </div>
      {errorMessage && (
        <div className="mix-deck-error" role="alert">
          <AlertCircle size={13} strokeWidth={2} aria-hidden="true" />
          <span>{errorMessage}</span>
        </div>
      )}
    </div>
  )
})

export interface TrackCompatHeaderProps {
  bpmA: number | null
  bpmB: number | null
  keyA: MusicalKey | null
  keyB: MusicalKey | null
  camelotDistance: number | null
  recommendedShiftB?: number
}

export const TrackCompatHeader = memo(function TrackCompatHeader({
  bpmA,
  bpmB,
  keyA,
  keyB,
  camelotDistance,
  recommendedShiftB = 0,
}: TrackCompatHeaderProps) {
  const { t } = useI18n()

  const formatDeckLine = (bpm: number | null, key: MusicalKey | null) => {
    const bpmText = bpm !== null && bpm > 0 ? `${bpm.toFixed(1)} BPM` : t.mixBpmUnknown
    const keyText = key ? `${key.label} (${key.camelot})` : t.mixKeyUnknown
    return `${bpmText} · ${keyText}`
  }

  let compatBadge: { label: string; tone: 'is-good' | 'is-mid' } | null = null
  if (camelotDistance !== null) {
    if (camelotDistance === 0) {
      compatBadge = { label: t.mixCompatibilityExact, tone: 'is-good' }
    } else if (camelotDistance <= 1) {
      compatBadge = { label: t.mixCompatibilityClose, tone: 'is-good' }
    } else if (recommendedShiftB !== 0) {
      const signed = recommendedShiftB > 0 ? `+${recommendedShiftB}` : `${recommendedShiftB}`
      compatBadge = {
        label: interpolate(t.mixCompatibilityShift, { semi: signed }),
        tone: 'is-mid',
      }
    }
  }

  return (
    <div className="mix-compat-strip">
      <div className="mix-compat-rows">
        <div className="mix-compat-row">
          <span className="mix-deck-tag mix-deck-tag--a">A</span>
          <span className="mix-compat-value">{formatDeckLine(bpmA, keyA)}</span>
        </div>
        <div className="mix-compat-row">
          <span className="mix-deck-tag mix-deck-tag--b">B</span>
          <span className="mix-compat-value">{formatDeckLine(bpmB, keyB)}</span>
        </div>
      </div>
      {compatBadge && (
        <span className={`mix-compat-badge ${compatBadge.tone}`}>{compatBadge.label}</span>
      )}
    </div>
  )
})
