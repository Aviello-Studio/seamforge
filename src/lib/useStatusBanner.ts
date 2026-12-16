import { useCallback, useEffect, useRef, useState } from 'react'

export function useStatusBanner() {
  const [statusText, setStatusText] = useState('')
  const statusTimerRef = useRef<number | null>(null)

  const clearStatusTimer = useCallback(() => {
    if (statusTimerRef.current !== null) {
      window.clearTimeout(statusTimerRef.current)
      statusTimerRef.current = null
    }
  }, [])

  const setStatus = useCallback(
    (next: string | ((prev: string) => string)) => {
      clearStatusTimer()
      setStatusText(next)
    },
    [clearStatusTimer],
  )

  const flashStatus = useCallback(
    (text: string, durationMs = 3500) => {
      clearStatusTimer()
      setStatusText(text)
      if (durationMs > 0) {
        statusTimerRef.current = window.setTimeout(() => {
          statusTimerRef.current = null
          setStatusText('')
        }, durationMs)
      }
    },
    [clearStatusTimer],
  )

  useEffect(() => clearStatusTimer, [clearStatusTimer])

  return { statusText, setStatus, flashStatus }
}
