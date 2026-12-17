/**
 * The third section of the wizard: a few real settings, chosen before the
 * first step so the theme is already right for the rest of it.
 *
 * Fully controlled. The wizard hands in `settings` and `updateSettings` from
 * the settings store it already subscribes to, and a click is written there
 * at once. There is no draft, so there is no state here and nothing to save
 * on the last screen.
 */
import type { Settings } from '../../types/settings'
import type { OnboardingSkin } from './onboarding-skin'
import { ONBOARDING_SECTIONS, PREFERENCE_ROWS } from './onboarding-guide'

export function OnboardingPreferences({ skin, settings, updateSettings }: {
  skin: OnboardingSkin
  settings: Settings
  updateSettings: (partial: Partial<Settings>) => void
}) {
  const muted = skin.isDark ? 'text-gray-400' : 'text-gray-500'
  return (
    <section
      aria-labelledby="onboarding-preferences"
      className={`rounded-xl border p-3 text-left space-y-1.5 ${skin.cardClass}`}
    >
      <div className="flex items-baseline justify-between gap-2">
        <h2 id="onboarding-preferences" className={`t-label font-semibold ${muted}`}>
          {ONBOARDING_SECTIONS.preferences.title}
        </h2>
        <span className={`t-micro ${muted}`}>Change anytime in Settings → General</span>
      </div>
      {PREFERENCE_ROWS.map((row) => {
        const current = row.selected(settings)
        return (
          <div key={row.key} role="group" aria-label={row.label} className="flex items-center justify-between gap-2">
            <span className="t-micro">{row.label}</span>
            <div className="flex gap-1">
              {row.options.map((option) => (
                <button
                  key={option.label}
                  type="button"
                  className="lu-control"
                  data-active={option.label === current}
                  aria-pressed={option.label === current}
                  onClick={() => updateSettings(option.patch)}
                >
                  {option.label}
                </button>
              ))}
            </div>
          </div>
        )
      })}
    </section>
  )
}
