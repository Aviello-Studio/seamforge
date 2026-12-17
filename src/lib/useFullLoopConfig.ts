import { useCallback, useLayoutEffect, useRef, useState } from 'react'
import type { FullLoopStrategy, FullTrackLoopResult, LoopScope } from '../api/types'

const DEFAULT_FULL_LOOP_TAIL_MS = 250
const DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO = 1.0

export interface FullLoopRenderConfig {
  active: boolean
  strategy: FullLoopStrategy
  tailMs: number
  microStretchRatio: number
}

export function useFullLoopConfig() {
  const [loopScope, setLoopScopeState] = useState<LoopScope>('section')
  const [fullLoopStrategy, setFullLoopStrategyState] = useState<FullLoopStrategy>('edgeWrap')
  const [fullLoopMicroStretch, setFullLoopMicroStretchState] = useState(true)
  const [fullLoopTailMs, setFullLoopTailMs] = useState(DEFAULT_FULL_LOOP_TAIL_MS)
  const [fullLoopMicroStretchRatio, setFullLoopMicroStretchRatio] = useState(
    DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO,
  )

  const fullLoopConfigRef = useRef<FullLoopRenderConfig>({
    active: false,
    strategy: 'edgeWrap',
    tailMs: DEFAULT_FULL_LOOP_TAIL_MS,
    microStretchRatio: DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO,
  })
  const fullLoopMicroStretchRef = useRef(fullLoopMicroStretch)
  const fullLoopMicroStretchRatioRef = useRef(fullLoopMicroStretchRatio)

  useLayoutEffect(() => {
    fullLoopMicroStretchRef.current = fullLoopMicroStretch
    fullLoopMicroStretchRatioRef.current = fullLoopMicroStretchRatio
    fullLoopConfigRef.current = {
      active: loopScope === 'fullTrack',
      strategy: fullLoopStrategy,
      tailMs: fullLoopTailMs,
      microStretchRatio: fullLoopMicroStretch ? fullLoopMicroStretchRatio : 1.0,
    }
  }, [
    fullLoopMicroStretch,
    fullLoopMicroStretchRatio,
    fullLoopStrategy,
    fullLoopTailMs,
    loopScope,
  ])

  const setLoopScope = useCallback((nextScope: LoopScope) => {
    setLoopScopeState(nextScope)
    fullLoopConfigRef.current = {
      ...fullLoopConfigRef.current,
      active: nextScope === 'fullTrack',
    }
  }, [])

  const setFullLoopStrategy = useCallback((strategy: FullLoopStrategy) => {
    setFullLoopStrategyState(strategy)
    fullLoopConfigRef.current = {
      ...fullLoopConfigRef.current,
      strategy,
    }
  }, [])

  const setFullLoopMicroStretch = useCallback((enabled: boolean) => {
    setFullLoopMicroStretchState(enabled)
    fullLoopMicroStretchRef.current = enabled
    fullLoopConfigRef.current = {
      ...fullLoopConfigRef.current,
      microStretchRatio: enabled ? fullLoopMicroStretchRatioRef.current : 1.0,
    }
  }, [])

  const applyFullLoopAnalysis = useCallback(
    (fullResult: FullTrackLoopResult, strategy: FullLoopStrategy) => {
      setFullLoopTailMs(fullResult.recommendedTailMs)
      setFullLoopMicroStretchRatio(fullResult.recommendedMicroStretch)
      fullLoopMicroStretchRatioRef.current = fullResult.recommendedMicroStretch
      fullLoopConfigRef.current = {
        active: true,
        strategy,
        tailMs: fullResult.recommendedTailMs,
        microStretchRatio: fullLoopMicroStretchRef.current
          ? fullResult.recommendedMicroStretch
          : 1.0,
      }
    },
    [],
  )

  const resetFullLoopParams = useCallback(() => {
    setFullLoopTailMs(DEFAULT_FULL_LOOP_TAIL_MS)
    setFullLoopMicroStretchRatio(DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO)
    fullLoopMicroStretchRatioRef.current = DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO
    fullLoopConfigRef.current = {
      ...fullLoopConfigRef.current,
      tailMs: DEFAULT_FULL_LOOP_TAIL_MS,
      microStretchRatio: DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO,
    }
  }, [])

  const resetFullLoopOnClear = useCallback(() => {
    setLoopScopeState('section')
    setFullLoopTailMs(DEFAULT_FULL_LOOP_TAIL_MS)
    setFullLoopMicroStretchRatio(DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO)
    fullLoopMicroStretchRatioRef.current = DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO
    fullLoopConfigRef.current = {
      ...fullLoopConfigRef.current,
      active: false,
      tailMs: DEFAULT_FULL_LOOP_TAIL_MS,
      microStretchRatio: DEFAULT_FULL_LOOP_MICRO_STRETCH_RATIO,
    }
  }, [])

  return {
    loopScope,
    setLoopScope,
    fullLoopStrategy,
    setFullLoopStrategy,
    fullLoopMicroStretch,
    setFullLoopMicroStretch,
    fullLoopTailMs,
    fullLoopMicroStretchRatio,
    fullLoopConfigRef,
    applyFullLoopAnalysis,
    resetFullLoopParams,
    resetFullLoopOnClear,
  }
}
