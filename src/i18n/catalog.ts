/**
 * Shared UI catalog contract. Locale packs are registered here only after the
 * entire user-facing catalog for that locale has been accepted.
 */
export const PLURAL_CATEGORIES = ['one', 'few', 'many', 'other'] as const

export type PluralCategory = (typeof PLURAL_CATEGORIES)[number]

export type PluralMessage = {
  readonly plural: string
  readonly forms: Readonly<Record<PluralCategory, string>>
}

export type CatalogMessage = string | PluralMessage
export type MessageCatalog = Readonly<Record<string, CatalogMessage>>
export type UiLocale = 'en' | 'pl'

/**
 * These representative English messages establish the shared message shape;
 * they do not claim to catalog the existing UI. Polish must be added as one
 * complete catalog before it becomes selectable.
 */
export const enCatalog = {
  'common.cancel': 'Cancel',
  'common.save': 'Save',
  'common.reset': 'Reset',
  'foundation.items': {
    plural: 'count',
    forms: {
      one: '{count} item',
      few: '{count} items',
      many: '{count} items',
      other: '{count} items',
    },
  },
} as const satisfies MessageCatalog

export const catalogs: Partial<Record<UiLocale, MessageCatalog>> = {
  en: enCatalog,
}

/**
 * Explicit acceptance gate. Add `pl` only in the change that lands the full
 * Polish catalog; a partial pack must never become the system-selected UI.
 */
const ACCEPTED_COMPLETE_CATALOGS: readonly UiLocale[] = ['en']

function hasSameKeys(candidate: MessageCatalog, baseline: MessageCatalog): boolean {
  const candidateKeys = Object.keys(candidate).sort()
  const baselineKeys = Object.keys(baseline).sort()
  return candidateKeys.length === baselineKeys.length
    && candidateKeys.every((key, index) => key === baselineKeys[index])
}

function hasCompletePluralForms(candidate: CatalogMessage, baseline: CatalogMessage): boolean {
  if (typeof baseline === 'string') {
    return typeof candidate === 'string'
      && candidate.trim().length > 0
      && [...candidate.matchAll(/\{([A-Za-z0-9_.-]+)\}/g)].map((match) => match[1]).sort().join('\0')
        === [...baseline.matchAll(/\{([A-Za-z0-9_.-]+)\}/g)].map((match) => match[1]).sort().join('\0')
  }
  if (typeof candidate === 'string' || candidate.plural !== baseline.plural) return false
  return PLURAL_CATEGORIES.every((category) => {
    const translated = candidate.forms[category]
    const source = baseline.forms[category]
    return typeof translated === 'string'
      && translated.trim().length > 0
      && [...translated.matchAll(/\{([A-Za-z0-9_.-]+)\}/g)].map((match) => match[1]).sort().join('\0')
        === [...source.matchAll(/\{([A-Za-z0-9_.-]+)\}/g)].map((match) => match[1]).sort().join('\0')
  })
}

export function isCatalogAvailable(locale: UiLocale): boolean {
  if (!ACCEPTED_COMPLETE_CATALOGS.includes(locale)) return false
  if (locale === 'en') return true
  const candidate = catalogs[locale]
  return candidate !== undefined
    && hasSameKeys(candidate, enCatalog)
    && Object.entries(enCatalog).every(([key, source]) => hasCompletePluralForms(candidate[key], source))
}

export function catalogFor(locale: UiLocale): MessageCatalog {
  return isCatalogAvailable(locale) ? catalogs[locale] ?? enCatalog : enCatalog
}
