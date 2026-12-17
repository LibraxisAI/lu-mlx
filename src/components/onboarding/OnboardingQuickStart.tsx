/**
 * The fourth section of the wizard, on the closing screen: what to do once
 * Finish is pressed. No state and no store; the copy lives in
 * ./onboarding-guide.
 */
import type { OnboardingSkin } from './onboarding-skin'
import { ONBOARDING_SECTIONS, quickStartSteps } from './onboarding-guide'

export function OnboardingQuickStart({ skin, isMac }: { skin: OnboardingSkin; isMac: boolean }) {
  const muted = skin.isDark ? 'text-gray-400' : 'text-gray-500'
  return (
    <section
      aria-labelledby="onboarding-quick-start"
      className={`rounded-xl border p-3 text-left space-y-2.5 ${skin.cardClass}`}
    >
      <h3 id="onboarding-quick-start" className="text-xs font-semibold">
        {ONBOARDING_SECTIONS.quickStart.title}
      </h3>
      <ol className="space-y-2">
        {quickStartSteps(isMac).map((step, i) => (
          <li key={step.id} className="flex items-start gap-2">
            <span
              aria-hidden
              className="w-5 h-5 shrink-0 rounded-full bg-lu-accent-soft flex items-center justify-center t-micro font-semibold"
            >
              {i + 1}
            </span>
            <p className="t-micro leading-snug">
              <span className="font-semibold">{step.title}.</span>{' '}
              <span className={muted}>{step.body}</span>
            </p>
          </li>
        ))}
      </ol>
    </section>
  )
}
