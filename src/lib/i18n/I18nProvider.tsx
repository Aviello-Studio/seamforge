import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from 'react'
import { en } from './locales/en'
import { LOCALES, type I18nContextValue, type Locale, type TranslationMap } from './types'

const STORAGE_KEY = 'seamforge.locale'
const SUPPORTED_LOCALE_SET = new Set<string>(LOCALES.map((option) => option.code))

const catalogCache = new Map<Locale, TranslationMap>([['en', en]])
const pendingLoads = new Map<Locale, Promise<TranslationMap>>()

const LOCALE_LOADERS: Record<Exclude<Locale, 'en'>, () => Promise<TranslationMap>> = {
  ru: () => import('./locales/ru').then((m) => m.ru),
  zh: () => import('./locales/zh').then((m) => m.zh),
  ja: () => import('./locales/ja').then((m) => m.ja),
  ko: () => import('./locales/ko').then((m) => m.ko),
  hi: () => import('./locales/hi').then((m) => m.hi),
  es: () => import('./locales/es').then((m) => m.es),
  de: () => import('./locales/de').then((m) => m.de),
}

export function isSupportedLocale(value: string): value is Locale {
  return SUPPORTED_LOCALE_SET.has(value)
}

export function loadLocaleCatalog(locale: Locale): Promise<TranslationMap> {
  const cached = catalogCache.get(locale)
  if (cached) return Promise.resolve(cached)
  if (locale === 'en') return Promise.resolve(en)

  const pending = pendingLoads.get(locale)
  if (pending) return pending

  const promise = LOCALE_LOADERS[locale]()
    .then((catalog) => {
      catalogCache.set(locale, catalog)
      return catalog
    })
    .finally(() => {
      pendingLoads.delete(locale)
    })
  pendingLoads.set(locale, promise)
  return promise
}

export function preloadLocale(locale: Locale): Promise<TranslationMap> {
  return loadLocaleCatalog(locale)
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

export async function preloadInitialLocale(): Promise<Locale> {
  const initial = detectInitialLocale()
  try {
    await preloadLocale(initial)
  } catch {
    // Keep English fallback catalog if the dynamic locale chunk fails to load.
  }
  return initial
}

const I18nContext = createContext<I18nContextValue>({
  locale: 'en',
  setLocale: () => undefined,
  t: en,
})

export function I18nProvider({
  children,
  initialLocale,
}: {
  children: ReactNode
  initialLocale?: Locale
}) {
  const [locale, setLocaleState] = useState<Locale>(() => initialLocale ?? detectInitialLocale())
  const [catalog, setCatalog] = useState<TranslationMap>(() => catalogCache.get(locale) ?? en)

  const setLocale = useCallback((next: Locale) => {
    setLocaleState(next)
    const cached = catalogCache.get(next)
    if (cached) {
      setCatalog(cached)
    }
    try {
      window.localStorage.setItem(STORAGE_KEY, next)
    } catch {
      // Ignore storage quota or restricted-context failures.
    }
  }, [])

  useEffect(() => {
    const cached = catalogCache.get(locale)
    if (cached) {
      setCatalog(cached)
      return
    }
    let active = true
    void loadLocaleCatalog(locale)
      .then((loaded) => {
        if (active) setCatalog(loaded)
      })
      .catch(() => {
        if (active) setCatalog(en)
      })
    return () => {
      active = false
    }
  }, [locale])

  useEffect(() => {
    if (typeof document !== 'undefined') {
      document.documentElement.lang = locale
    }
  }, [locale])

  const value = useMemo<I18nContextValue>(
    () => ({
      locale,
      setLocale,
      t: catalog,
    }),
    [catalog, locale, setLocale],
  )

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext)
}
