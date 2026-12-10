import { describe, expect, it } from 'vitest'

import { formatMessage, type MessageCatalog } from '..'
import { readLocalePreference, resetLocalePreference, resolveUiLocale, writeLocalePreference } from '../locale'

function memoryStorage() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
    removeItem: (key: string) => values.delete(key),
  }
}

describe('UI language foundation', () => {
  it('keeps unaccepted Polish catalogs unavailable for system and manual choices', () => {
    expect(resolveUiLocale('system', ['pl-PL', 'en-GB'])).toBe('en')
    expect(resolveUiLocale('pl', ['pl-PL'])).toBe('en')
  })

  it('round-trips an explicit locale and returns to the system preference on reset', () => {
    const storage = memoryStorage()
    expect(readLocalePreference(storage)).toBe('system')
    expect(writeLocalePreference('en', storage)).toBe(true)
    expect(readLocalePreference(storage)).toBe('en')
    expect(resetLocalePreference(storage)).toBe(true)
    expect(readLocalePreference(storage)).toBe('system')
  })

  it('formats all four Polish plural forms before catalog acceptance', () => {
    const sample: MessageCatalog = {
      messages: {
        plural: 'count',
        forms: {
          one: '{count} wiadomość',
          few: '{count} wiadomości',
          many: '{count} wiadomości',
          other: '{count} wiadomości (część)',
        },
      },
    }

    expect([1, 2, 5, 1.5].map((count) => formatMessage(sample, 'messages', 'pl', { count })))
      .toEqual(['1 wiadomość', '2 wiadomości', '5 wiadomości', '1,5 wiadomości (część)'])
  })
})
