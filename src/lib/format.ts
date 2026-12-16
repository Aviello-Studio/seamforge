export function clamp(value: number, min: number, max: number): number {
  if (Number.isNaN(value)) return min
  if (min > max) return Math.min(Math.max(value, max), min)
  return Math.min(Math.max(value, min), max)
}

function formatClock(seconds: number, subScale: number, subDigits: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) {
    return `0:00.${'0'.repeat(subDigits)}`
  }
  const totalSub = Math.round(seconds * subScale)
  const sub = totalSub % subScale
  const totalSec = Math.floor(totalSub / subScale)
  const sec = totalSec % 60
  const min = Math.floor(totalSec / 60)
  return `${min}:${String(sec).padStart(2, '0')}.${String(sub).padStart(subDigits, '0')}`
}

export function formatTime(seconds: number): string {
  return formatClock(seconds, 100, 2)
}

export function formatTimeDetailed(seconds: number): string {
  return formatClock(seconds, 1000, 3)
}

export type ExportNameKind = 'loop' | 'transition' | 'mashup'

export function defaultExportFileName(sourceName: string, kind: ExportNameKind = 'loop'): string {
  const tag = kind === 'loop' ? 'seamless' : kind
  const fallbackBase = kind === 'loop' ? 'loop' : 'mix'
  const trimmed = sourceName.trim()
  if (!trimmed) {
    return `${fallbackBase}-${tag}.wav`
  }
  const lastSlash = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
  const fileOnly = lastSlash >= 0 ? trimmed.slice(lastSlash + 1) : trimmed
  if (!fileOnly) {
    return `${fallbackBase}-${tag}.wav`
  }
  const dotIndex = fileOnly.lastIndexOf('.')
  const base = dotIndex > 0 ? fileOnly.slice(0, dotIndex) : fileOnly
  return `${base}-${tag}.wav`
}
