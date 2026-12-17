/**
 * The first two sections of the wizard, on the welcome screen: what LU is and
 * how it works. No state and no store; the copy lives in ./onboarding-guide.
 */
import { HardDrive, Image as ImageIcon, MessageSquare, type LucideIcon } from 'lucide-react'
import { ICON_MD } from '../ui/icon-size'
import type { OnboardingSkin } from './onboarding-skin'
import { ONBOARDING_SECTIONS, WHAT_IT_IS, howItWorksItems } from './onboarding-guide'

const ICONS: Record<string, LucideIcon> = {
  text: MessageSquare,
  media: ImageIcon,
  storage: HardDrive,
}

export function OnboardingIntro({ skin, isMac }: { skin: OnboardingSkin; isMac: boolean }) {
  const muted = skin.isDark ? 'text-gray-400' : 'text-gray-500'
  return (
    <div className={`rounded-xl border p-3 text-left space-y-3 ${skin.cardClass}`}>
      <section aria-labelledby="onboarding-what-it-is" className="space-y-1">
        <h2 id="onboarding-what-it-is" className={`t-label font-semibold ${muted}`}>
          {ONBOARDING_SECTIONS.whatItIs.title}
        </h2>
        <p className="t-micro leading-relaxed">{WHAT_IT_IS}</p>
      </section>
      <section aria-labelledby="onboarding-how-it-works" className="space-y-1.5">
        <h2 id="onboarding-how-it-works" className={`t-label font-semibold ${muted}`}>
          {ONBOARDING_SECTIONS.howItWorks.title}
        </h2>
        <ul className="space-y-1.5">
          {howItWorksItems(isMac).map((item) => {
            const Icon = ICONS[item.id]
            return (
              <li key={item.id} className="flex items-start gap-2">
                <Icon size={ICON_MD} aria-hidden className="shrink-0 text-lu-accent" />
                <p className="t-micro leading-snug">
                  <span className="font-semibold">{item.title}.</span>{' '}
                  <span className={muted}>{item.body}</span>
                </p>
              </li>
            )
          })}
        </ul>
      </section>
    </div>
  )
}
