import { beforeAll, describe, expect, it } from 'vitest'
import type { AnalysisStageKey } from '../api/types'
import {
  BACKEND_STAGE_KEY_MAP,
  formatBarsLocalized,
  formatChannelLabel,
  formatSampleRateLocalized,
  isSupportedLocale,
  loadLocaleCatalog,
  LOCALES,
  preloadInitialLocale,
  preloadLocale,
  translateAnalysisStage,
  type Locale,
  type TranslationMap,
} from './i18n'

const EXPECTED_LOCALES: Locale[] = ['en', 'ru', 'zh', 'ja', 'ko', 'hi', 'es', 'de']

describe('i18n translations', () => {
  const catalogs = {} as Record<Locale, TranslationMap>

  beforeAll(async () => {
    const entries = await Promise.all(
      EXPECTED_LOCALES.map(async (locale) => [locale, await loadLocaleCatalog(locale)] as const),
    )
    for (const [locale, map] of entries) {
      catalogs[locale] = map
    }
  })

  it('defines all 8 supported locales in LOCALES and supports synchronous locale validation', async () => {
    expect(LOCALES.map((item) => item.code)).toEqual(EXPECTED_LOCALES)
    expect(LOCALES.find((item) => item.code === 'ko')?.label).toBe('한국어')
    expect(LOCALES.find((item) => item.code === 'hi')?.label).toBe('हिन्दी')
    expect(Object.keys(catalogs).sort()).toEqual([...EXPECTED_LOCALES].sort())
    expect(isSupportedLocale('ko')).toBe(true)
    expect(isSupportedLocale('hi')).toBe(true)
    expect(isSupportedLocale('fr')).toBe(false)
    expect(await preloadLocale('ru')).toBe(catalogs.ru)
  })

  it('has identical key sets, placeholders, and non-empty strings across all 8 locales', () => {
    const baseKeys = Object.keys(catalogs.en).sort()
    expect(baseKeys.length).toBeGreaterThan(0)
    const extractPlaceholders = (text: string) => [...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort()

    for (const locale of EXPECTED_LOCALES) {
      const map = catalogs[locale]
      expect(Object.keys(map).sort()).toEqual(baseKeys)
      for (const key of baseKeys) {
        const value = map[key as keyof TranslationMap]
        expect(typeof value, `${locale}.${key} should be string`).toBe('string')
        expect(value.trim().length, `${locale}.${key} should be non-empty`).toBeGreaterThan(0)
        const expectedVars = extractPlaceholders(catalogs.en[key as keyof TranslationMap])
        expect(
          extractPlaceholders(value),
          `${locale}.${key} placeholders should match en`,
        ).toEqual(expectedVars)
      }
    }
  })

  it('maps all 10 canonical ASCII stage keys to distinct localized strings across all 8 locales', () => {
    const canonicalStages: AnalysisStageKey[] = [
      'preparing',
      'features',
      'hpss',
      'chromaVocal',
      'tempo',
      'candidates',
      'seamAlign',
      'ranking',
      'rendering',
      'done',
    ]
    expect(Object.keys(BACKEND_STAGE_KEY_MAP).sort()).toEqual([...canonicalStages].sort())

    expect(translateAnalysisStage('features', catalogs.en)).toBe('Spectral analysis')
    expect(translateAnalysisStage('hpss', catalogs.en)).toBe(
      'Separating harmonics and percussion',
    )
    expect(translateAnalysisStage('chromaVocal', catalogs.ru)).toBe(
      'Анализ гармонии и вокала',
    )
    expect(translateAnalysisStage('done', catalogs.ja)).toBe('解析完了')
    expect(translateAnalysisStage('done', catalogs.ko)).toBe('분석 완료')
    expect(translateAnalysisStage('done', catalogs.hi)).toBe('विश्लेषण पूरा हुआ')
    expect(translateAnalysisStage('Custom stage', catalogs.de)).toBe('Custom stage')
    expect(translateAnalysisStage('toString', catalogs.en)).toBe('toString')

    const cyrillicRe = /[А-Яа-яЁё]/
    for (const locale of EXPECTED_LOCALES) {
      const seen = new Set<string>()
      for (const stage of canonicalStages) {
        const translated = translateAnalysisStage(stage, catalogs[locale])
        expect(translated.trim().length, `${locale}.${stage} should be non-empty`).toBeGreaterThan(
          0,
        )
        expect(translated, `${locale} should translate "${stage}"`).not.toBe(stage)
        if (locale !== 'ru') {
          expect(
            cyrillicRe.test(translated),
            `${locale}.${stage} should not leak Russian text`,
          ).toBe(false)
        }
        seen.add(translated)
      }
      expect(seen.size, `${locale} should have 10 distinct stage labels`).toBe(
        canonicalStages.length,
      )
    }
  })

  it('uses plain user-facing language without raw DSP jargon across all 8 locales', () => {
    const forbiddenRe =
      /\(STFT\)|zero crossing|过零点|ゼロクロス|제로\s*크로싱|ज़ीरो\s*क्रॉसिंग|जीरो\s*क्रॉसिंग|cruce por cero|Nulldurchgang|oscilloscope|осциллограм|示波器|オシロスコープ|오실로스코프|ऑसिलोस्कोप|osciloscopio|Oszilloskop|phase-align|위상\s*정렬|फ़ेज़[\s-]*अलाइन|फेज[\s-]*अलाइन|sub-bass|\bRMS\b|\bFFT\b|\bHPSS\b|REPET-SIM|\bLR4\b|\bWSOLA\b|\bSVAD\b|\bLUFS\b|\bCENS\b|constant-gain/i

    for (const locale of EXPECTED_LOCALES) {
      const map = catalogs[locale]
      for (const [key, value] of Object.entries(map)) {
        expect(
          forbiddenRe.test(value),
          `${locale}.${key} leaked DSP jargon: "${value}"`,
        ).toBe(false)
      }
      expect(map.transportExportModeTaggedWavDesc).toContain('smpl / LOOPSTART')
    }

    expect(catalogs.es.helpRowSeam).toContain('2,5 s')
    expect(catalogs.de.helpRowSeam).toContain('2,5 s')
  })

  it('preloads saved non-English locale from localStorage via preloadInitialLocale', async () => {
    window.localStorage.setItem('seamforge.locale', 'ja')
    try {
      const detected = await preloadInitialLocale()
      expect(detected).toBe('ja')
    } finally {
      window.localStorage.removeItem('seamforge.locale')
    }
  })
})

describe('formatBarsLocalized', () => {
  it('formats singular and plural forms across all 8 locales', () => {
    expect(formatBarsLocalized(1, 'en')).toBe('1 bar')
    expect(formatBarsLocalized(4, 'en')).toBe('4 bars')

    expect(formatBarsLocalized(1, 'ru')).toBe('1 такт')
    expect(formatBarsLocalized(2, 'ru')).toBe('2 такта')
    expect(formatBarsLocalized(5, 'ru')).toBe('5 тактов')
    expect(formatBarsLocalized(11, 'ru')).toBe('11 тактов')
    expect(formatBarsLocalized(14, 'ru')).toBe('14 тактов')
    expect(formatBarsLocalized(21, 'ru')).toBe('21 такт')
    expect(formatBarsLocalized(22, 'ru')).toBe('22 такта')

    expect(formatBarsLocalized(8, 'zh')).toBe('8 小节')
    expect(formatBarsLocalized(8, 'ja')).toBe('8 小節')

    expect(formatBarsLocalized(1, 'ko')).toBe('1 마디')
    expect(formatBarsLocalized(4, 'ko')).toBe('4 마디')

    expect(formatBarsLocalized(1, 'hi')).toBe('1 बार')
    expect(formatBarsLocalized(4, 'hi')).toBe('4 बार')

    expect(formatBarsLocalized(1, 'es')).toBe('1 compás')
    expect(formatBarsLocalized(8, 'es')).toBe('8 compases')

    expect(formatBarsLocalized(1, 'de')).toBe('1 Takt')
    expect(formatBarsLocalized(8, 'de')).toBe('8 Takte')
  })
})

describe('formatChannelLabel', () => {
  it('formats mono, stereo, and multi-channel labels across all 8 locales', () => {
    expect(formatChannelLabel(1, 'en')).toBe('Mono')
    expect(formatChannelLabel(2, 'en')).toBe('Stereo')
    expect(formatChannelLabel(6, 'en')).toBe('6 ch')

    expect(formatChannelLabel(1, 'ru')).toBe('Моно')
    expect(formatChannelLabel(2, 'ru')).toBe('Стерео')
    expect(formatChannelLabel(6, 'ru')).toBe('6 кан.')

    expect(formatChannelLabel(1, 'zh')).toBe('单声道')
    expect(formatChannelLabel(2, 'zh')).toBe('立体声')
    expect(formatChannelLabel(6, 'zh')).toBe('6 声道')

    expect(formatChannelLabel(1, 'ja')).toBe('モノラル')
    expect(formatChannelLabel(2, 'ja')).toBe('ステレオ')
    expect(formatChannelLabel(6, 'ja')).toBe('6 ch')

    expect(formatChannelLabel(1, 'ko')).toBe('모노')
    expect(formatChannelLabel(2, 'ko')).toBe('스테레오')
    expect(formatChannelLabel(6, 'ko')).toBe('6 ch')

    expect(formatChannelLabel(1, 'hi')).toBe('मोनो')
    expect(formatChannelLabel(2, 'hi')).toBe('स्टीरियो')
    expect(formatChannelLabel(6, 'hi')).toBe('6 ch')

    expect(formatChannelLabel(1, 'es')).toBe('Mono')
    expect(formatChannelLabel(2, 'es')).toBe('Estéreo')
    expect(formatChannelLabel(6, 'es')).toBe('6 can.')

    expect(formatChannelLabel(1, 'de')).toBe('Mono')
    expect(formatChannelLabel(2, 'de')).toBe('Stereo')
    expect(formatChannelLabel(6, 'de')).toBe('6 Kan.')
  })
})

describe('formatSampleRateLocalized', () => {
  it('uses кГц/Гц for Russian and kHz/Hz for other locales across standard and edge rates', () => {
    expect(formatSampleRateLocalized(44100, 'ru')).toBe('44.1 кГц')
    expect(formatSampleRateLocalized(48000, 'ru')).toBe('48 кГц')
    expect(formatSampleRateLocalized(96000, 'ru')).toBe('96 кГц')
    expect(formatSampleRateLocalized(22050, 'ru')).toBe('22.05 кГц')
    expect(formatSampleRateLocalized(192000, 'ru')).toBe('192 кГц')
    expect(formatSampleRateLocalized(800, 'ru')).toBe('800 Гц')
    expect(formatSampleRateLocalized(0, 'ru')).toBe('0 Гц')
    expect(formatSampleRateLocalized(-48000, 'ru')).toBe('0 Гц')
    expect(formatSampleRateLocalized(Number.NaN, 'ru')).toBe('0 Гц')

    for (const locale of ['en', 'zh', 'ja', 'ko', 'hi', 'es', 'de'] as const) {
      expect(formatSampleRateLocalized(44100, locale)).toBe('44.1 kHz')
      expect(formatSampleRateLocalized(48000, locale)).toBe('48 kHz')
      expect(formatSampleRateLocalized(96000, locale)).toBe('96 kHz')
      expect(formatSampleRateLocalized(22050, locale)).toBe('22.05 kHz')
      expect(formatSampleRateLocalized(192000, locale)).toBe('192 kHz')
      expect(formatSampleRateLocalized(800, locale)).toBe('800 Hz')
      expect(formatSampleRateLocalized(0, locale)).toBe('0 Hz')
      expect(formatSampleRateLocalized(-48000, locale)).toBe('0 Hz')
      expect(formatSampleRateLocalized(Number.NaN, locale)).toBe('0 Hz')
    }
  })
})
