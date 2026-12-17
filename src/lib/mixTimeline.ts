import type { TransitionCandidate, TransitionPreviewData } from '../api/types'
import { clamp } from './format'

export interface TransitionTimeline {
  durationA: number
  durationB: number
  exitA: number
  entryB: number
  ovA: number
  ovB: number
  ovOut: number
  transStart: number
  transEnd: number
  totalDur: number
  postBDur: number
  postBSrcStart: number
  postBSrcSpan: number
}

export interface TransitionCueOverride {
  exitASec?: number | null
  entryBSec?: number | null
  useLiveExitA?: boolean
}

export function buildTransitionTimeline(
  durationA: number,
  durationB: number,
  selected: TransitionCandidate | null,
  preview: TransitionPreviewData | null,
  enableTempoRamp = false,
  cueOverride?: TransitionCueOverride,
): TransitionTimeline {
  const overrideExit = cueOverride?.exitASec ?? null
  const overrideEntry = cueOverride?.entryBSec ?? null
  const exitA =
    cueOverride?.useLiveExitA && overrideExit !== null
      ? overrideExit
      : preview
        ? preview.transitionStartSec
        : (overrideExit ?? selected?.exitASec ?? durationA)
  const entryB = overrideEntry ?? selected?.entryBSec ?? 0
  const ovOut = preview
    ? Math.max(0, preview.transitionEndSec - preview.transitionStartSec)
    : (selected?.overlapSec ?? 0)
  const speedB = selected?.speedRatioB && selected.speedRatioB > 0 ? selected.speedRatioB : 1
  let rampFactor = 1
  if (enableTempoRamp && Math.abs(speedB - 1) > 1e-3) {
    const endSpeedA = clamp(1 / speedB, 0.5, 2.0)
    if (Math.abs(endSpeedA - 1) > 1e-6) {
      rampFactor = Math.log(endSpeedA) / (endSpeedA - 1)
    }
  }
  const ovA = Math.min(Math.max(0, durationA - exitA), ovOut / rampFactor)
  const ovB = durationB > 0 ? Math.min(Math.max(0, durationB - entryB), ovA * speedB) : 0
  const transStart = preview ? preview.transitionStartSec : exitA
  const transEnd = preview ? preview.transitionEndSec : exitA + ovA
  const totalDur = preview ? preview.totalDurationSec : 0
  const postBDur = Math.max(0, totalDur - transEnd)
  const postBSrcStart = entryB + ovB
  const postBSrcSpan = durationB > 0 ? Math.max(0, durationB - postBSrcStart) : 0
  return {
    durationA,
    durationB,
    exitA,
    entryB,
    ovA,
    ovB,
    ovOut,
    transStart,
    transEnd,
    totalDur,
    postBDur,
    postBSrcStart,
    postBSrcSpan,
  }
}

export function transitionDeckAPlayhead(tl: TransitionTimeline, mixPosSec: number): number | null {
  if (tl.totalDur <= 0) return null
  if (mixPosSec <= tl.transStart) return clamp(mixPosSec, 0, tl.durationA)
  if (mixPosSec <= tl.transEnd && tl.ovOut > 1e-6) {
    const u = (mixPosSec - tl.transStart) / tl.ovOut
    return clamp(tl.exitA + u * tl.ovA, 0, tl.durationA)
  }
  return null
}

export function transitionDeckBPlayhead(tl: TransitionTimeline, mixPosSec: number): number | null {
  if (tl.totalDur <= 0 || tl.durationB <= 0) return null
  if (mixPosSec < tl.transStart) return null
  if (mixPosSec <= tl.transEnd && tl.ovOut > 1e-6) {
    const u = (mixPosSec - tl.transStart) / tl.ovOut
    return clamp(tl.entryB + u * tl.ovB, 0, tl.durationB)
  }
  if (tl.postBDur > 1e-6) {
    const frac = clamp((mixPosSec - tl.transEnd) / tl.postBDur, 0, 1)
    return clamp(tl.postBSrcStart + frac * tl.postBSrcSpan, 0, tl.durationB)
  }
  return clamp(tl.postBSrcStart, 0, tl.durationB)
}

export function transitionSeekFromDeckA(tl: TransitionTimeline, deckSec: number): number {
  if (tl.totalDur <= 0) return 0
  if (deckSec <= tl.exitA) return clamp(deckSec, 0, tl.totalDur)
  if (tl.ovA > 1e-6 && deckSec <= tl.exitA + tl.ovA) {
    const u = (deckSec - tl.exitA) / tl.ovA
    return clamp(tl.transStart + u * tl.ovOut, 0, tl.totalDur)
  }
  return clamp(tl.transEnd, 0, tl.totalDur)
}

export function transitionSeekFromDeckB(tl: TransitionTimeline, deckSec: number): number {
  if (tl.totalDur <= 0 || tl.durationB <= 0) return 0
  if (deckSec <= tl.entryB) return clamp(tl.transStart, 0, tl.totalDur)
  if (tl.ovB > 1e-6 && deckSec <= tl.postBSrcStart) {
    const u = (deckSec - tl.entryB) / tl.ovB
    return clamp(tl.transStart + u * tl.ovOut, 0, tl.totalDur)
  }
  if (tl.postBSrcSpan > 1e-6) {
    const frac = clamp((deckSec - tl.postBSrcStart) / tl.postBSrcSpan, 0, 1)
    return clamp(tl.transEnd + frac * tl.postBDur, 0, tl.totalDur)
  }
  return clamp(tl.transEnd, 0, tl.totalDur)
}

export function transitionCurveProgress(tl: TransitionTimeline, mixPosSec: number): number | null {
  if (tl.ovOut <= 1e-6) return null
  if (mixPosSec < tl.transStart || mixPosSec > tl.transEnd) return null
  return clamp((mixPosSec - tl.transStart) / tl.ovOut, 0, 1)
}
