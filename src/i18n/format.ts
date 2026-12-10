import type { MessageCatalog, PluralMessage, UiLocale } from './catalog'

export type MessageValues = Readonly<Record<string, string | number>>

function interpolate(template: string, values: MessageValues, locale: UiLocale): string {
  return template.replace(/\{([A-Za-z0-9_.-]+)\}/g, (placeholder, name: string) => {
    if (!Object.hasOwn(values, name)) return placeholder
    const value = values[name]
    return typeof value === 'number' ? formatNumber(value, locale) : value
  })
}

export function formatMessage(
  catalog: MessageCatalog,
  key: string,
  locale: UiLocale,
  values: MessageValues = {},
): string {
  const message = catalog[key]
  if (message === undefined) return key
  if (typeof message === 'string') return interpolate(message, values, locale)

  const pluralMessage = message as PluralMessage
  const count = values[pluralMessage.plural]
  if (typeof count !== 'number' || !Number.isFinite(count)) return key

  const category = new Intl.PluralRules(locale).select(count)
  const template = pluralMessage.forms[category as keyof typeof pluralMessage.forms]
    ?? pluralMessage.forms.other
  return interpolate(template, values, locale)
}

export function formatNumber(value: number, locale: UiLocale, options?: Intl.NumberFormatOptions): string {
  return new Intl.NumberFormat(locale, options).format(value)
}

export function formatDate(value: Date | number, locale: UiLocale, options?: Intl.DateTimeFormatOptions): string {
  return new Intl.DateTimeFormat(locale, options).format(value)
}
