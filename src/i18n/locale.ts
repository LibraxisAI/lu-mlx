import { isCatalogAvailable, type UiLocale } from './catalog'

export const DEFAULT_UI_LOCALE: UiLocale = 'en'
export const UI_LOCALE_PREFERENCE_KEY = 'lu-ui-locale-preference'

export type LocalePreference = 'system' | UiLocale

type LocaleStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>

function browserStorage(): LocaleStorage | undefined {
  try {
    return typeof localStorage === 'undefined' ? undefined : localStorage
  } catch {
    return undefined
  }
}

export function normalizeUiLocale(tag: string | null | undefined): UiLocale | undefined {
  if (!tag) return undefined
  const language = tag.trim().replaceAll('_', '-').split('-')[0]?.toLowerCase()
  return language === 'en' || language === 'pl' ? language : undefined
}

export function readLocalePreference(storage = browserStorage()): LocalePreference {
  if (!storage) return 'system'
  try {
    const stored = storage.getItem(UI_LOCALE_PREFERENCE_KEY)
    return stored === 'en' || stored === 'pl' ? stored : 'system'
  } catch {
    return 'system'
  }
}

function applyLocalePreference(preference: LocalePreference): UiLocale {
  const systemLocales = typeof navigator === 'undefined'
    ? []
    : [...(navigator.languages ?? []), navigator.language]
  const locale = resolveUiLocale(preference, systemLocales)
  if (typeof document !== 'undefined') document.documentElement.lang = locale
  return locale
}

export function writeLocalePreference(preference: LocalePreference, storage = browserStorage()): boolean {
  if (!storage) return false
  try {
    if (preference === 'system') storage.removeItem(UI_LOCALE_PREFERENCE_KEY)
    else storage.setItem(UI_LOCALE_PREFERENCE_KEY, preference)
    applyLocalePreference(preference)
    return true
  } catch {
    return false
  }
}

/** Reset means returning to the system preference by removing the override. */
export function resetLocalePreference(storage = browserStorage()): boolean {
  if (!storage) return false
  try {
    storage.removeItem(UI_LOCALE_PREFERENCE_KEY)
    applyLocalePreference('system')
    return true
  } catch {
    return false
  }
}

export function resolveUiLocale(
  preference: LocalePreference,
  systemLocales: readonly string[],
): UiLocale {
  if (preference !== 'system') {
    return isCatalogAvailable(preference) ? preference : DEFAULT_UI_LOCALE
  }

  for (const tag of systemLocales) {
    const locale = normalizeUiLocale(tag)
    if (locale && isCatalogAvailable(locale)) return locale
  }
  return DEFAULT_UI_LOCALE
}

export function initializeUiLocale(): UiLocale {
  return applyLocalePreference(readLocalePreference())
}
