import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from 'react'
import { de } from './locales/de'
import { en } from './locales/en'
import { es } from './locales/es'
import { hi } from './locales/hi'
import { ja } from './locales/ja'
import { ko } from './locales/ko'
import { ru } from './locales/ru'
import { zh } from './locales/zh'
import type { I18nContextValue, Locale, TranslationMap } from './types'

export const TRANSLATIONS: Record<Locale, TranslationMap> = {
  en,
  ru,
  zh,
  ja,
  ko,
  hi,
  es,
  de,
}

const STORAGE_KEY = 'seamforge.locale'

export function isSupportedLocale(value: string): value is Locale {
  return Object.hasOwn(TRANSLATIONS, value)
}

function detectInitialLocale(): Locale {
  try {
    if (typeof window !== 'undefined' && window.localStorage) {
      const saved = window.localStorage.getItem(STORAGE_KEY)
      if (saved && isSupportedLocale(saved)) {
        return saved
      }
    }
  } catch {
    // localStorage may throw in restricted webview contexts.
  }

  if (typeof navigator !== 'undefined' && typeof navigator.language === 'string') {
    const prefix = navigator.language.toLowerCase().split(/[-_]/)[0]
    if (isSupportedLocale(prefix)) {
      return prefix
    }
  }

  return 'en'
}

const I18nContext = createContext<I18nContextValue>({
  locale: 'en',
  setLocale: () => undefined,
  t: TRANSLATIONS.en,
})

export function I18nProvider({
  children,
  initialLocale,
}: {
  children: ReactNode
  initialLocale?: Locale
}) {
  const [locale, setLocaleState] = useState<Locale>(() => initialLocale ?? detectInitialLocale())

  const setLocale = useCallback((next: Locale) => {
    setLocaleState(next)
    try {
      window.localStorage.setItem(STORAGE_KEY, next)
    } catch {
      // Ignore storage quota or restricted-context failures.
    }
  }, [])

  useEffect(() => {
    if (typeof document !== 'undefined') {
      document.documentElement.lang = locale
    }
  }, [locale])

  const value = useMemo<I18nContextValue>(
    () => ({
      locale,
      setLocale,
      t: TRANSLATIONS[locale],
    }),
    [locale, setLocale],
  )

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext)
}
