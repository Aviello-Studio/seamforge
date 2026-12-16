import type { AnalysisStageKey } from '../../api/types'
import type { Locale, TranslationMap } from './types'

export const BACKEND_STAGE_KEY_MAP: Record<AnalysisStageKey, keyof TranslationMap> = {
  preparing: 'stagePrepare',
  features: 'stageStft',
  hpss: 'stageHpss',
  chromaVocal: 'stageChromaVocal',
  tempo: 'stageTempo',
  candidates: 'stageSearch',
  seamAlign: 'stagePhase',
  ranking: 'stageSelect',
  rendering: 'stageRendering',
  done: 'stageDone',
}

export function interpolate(template: string, vars: Record<string, string | number>): string {
  return template.replace(/\{(\w+)\}/g, (_, key: string) =>
    Object.hasOwn(vars, key) ? String(vars[key]) : `{${key}}`,
  )
}

export function translateAnalysisStage(stage: string, t: TranslationMap): string {
  if (!stage) return ''
  if (Object.hasOwn(BACKEND_STAGE_KEY_MAP, stage)) {
    return t[BACKEND_STAGE_KEY_MAP[stage as AnalysisStageKey]]
  }
  return stage
}

export function formatBarsLocalized(bars: number, locale: Locale): string {
  const n = Math.abs(Math.round(bars))
  switch (locale) {
    case 'ru': {
      const mod100 = n % 100
      const mod10 = n % 10
      if (mod100 >= 11 && mod100 <= 14) return `${n} тактов`
      if (mod10 === 1) return `${n} такт`
      if (mod10 >= 2 && mod10 <= 4) return `${n} такта`
      return `${n} тактов`
    }
    case 'en':
      return n === 1 ? '1 bar' : `${n} bars`
    case 'zh':
      return `${n} 小节`
    case 'ja':
      return `${n} 小節`
    case 'ko':
      return `${n} 마디`
    case 'hi':
      return `${n} बार`
    case 'es':
      return n === 1 ? '1 compás' : `${n} compases`
    case 'de':
      return n === 1 ? '1 Takt' : `${n} Takte`
  }
}

export function formatSampleRateLocalized(hz: number, locale: Locale): string {
  const hzUnit = locale === 'ru' ? 'Гц' : 'Hz'
  const khzUnit = locale === 'ru' ? 'кГц' : 'kHz'
  if (!Number.isFinite(hz) || hz <= 0) {
    return `0 ${hzUnit}`
  }
  if (hz < 1000) {
    return `${Math.round(hz)} ${hzUnit}`
  }
  const khz = hz / 1000
  if (Number.isInteger(khz)) {
    return `${khz} ${khzUnit}`
  }
  return `${Number(khz.toFixed(2))} ${khzUnit}`
}

const CHANNEL_LABELS: Record<Locale, { mono: string; stereo: string; multi: (n: number) => string }> = {
  en: { mono: 'Mono', stereo: 'Stereo', multi: (n) => `${n} ch` },
  ru: { mono: 'Моно', stereo: 'Стерео', multi: (n) => `${n} кан.` },
  zh: { mono: '单声道', stereo: '立体声', multi: (n) => `${n} 声道` },
  ja: { mono: 'モノラル', stereo: 'ステレオ', multi: (n) => `${n} ch` },
  ko: { mono: '모노', stereo: '스테레오', multi: (n) => `${n} ch` },
  hi: { mono: 'मोनो', stereo: 'स्टीरियो', multi: (n) => `${n} ch` },
  es: { mono: 'Mono', stereo: 'Estéreo', multi: (n) => `${n} can.` },
  de: { mono: 'Mono', stereo: 'Stereo', multi: (n) => `${n} Kan.` },
}

export function formatChannelLabel(channels: number, locale: Locale): string {
  const labels = CHANNEL_LABELS[locale]
  if (channels === 1) return labels.mono
  if (channels === 2) return labels.stereo
  return labels.multi(channels)
}
