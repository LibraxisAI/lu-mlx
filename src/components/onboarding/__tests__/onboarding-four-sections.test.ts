/**
 * @vitest-environment jsdom
 *
 * The four sections of the first run: What it is, How it works, Preferences,
 * Quick Start.
 *
 * Two kinds of assertion, and they answer different questions:
 *
 *   — The real `Onboarding` is rendered and clicked, from the welcome screen
 *     to Finish. The four work steps are stubbed (they have their own tests);
 *     what is under test is the shell and the two screens it draws itself.
 *   — The copy names controls of the app. Those names are held against the
 *     source of the control, the way models/__tests__/
 *     hints-name-real-controls.test.ts does it, so a rename breaks this file
 *     and not the first five minutes of a new user.
 *
 * Run: npx vitest run src/components/onboarding/__tests__/onboarding-four-sections.test.ts
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { createElement, type ReactNode } from 'react'
import { render, screen, cleanup, fireEvent, within } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const host = vi.hoisted(() => ({ mac: false }))

vi.mock('../../../api/backend', () => ({
  backendCall: vi.fn(async () => ({})),
  isTauri: () => false,
  isMacOS: () => host.mac,
  openExternal: vi.fn(),
  secretGet: vi.fn().mockRejectedValue(new Error('no keychain here')),
  secretSet: vi.fn(),
  secretDelete: vi.fn(),
}))
// Screen changes are instant here: jsdom never finishes an exit animation,
// and `mode="wait"` would hold the next screen back for good.
vi.mock('framer-motion', () => ({
  motion: {
    div: ({ className, children }: { className?: string; children?: ReactNode }) =>
      createElement('div', { className }, children),
  },
  AnimatePresence: ({ children }: { children?: ReactNode }) => children,
}))
vi.mock('../use-backend-scan', () => ({
  useBackendScan: () => ({
    detectedBackends: [], detecting: false, selectedBackend: 'builtin',
    setSelectedBackend: () => {}, lmstudioOfflineDetected: false, lmstudioModelCount: 0,
    runDetection: async () => {}, stopDetection: () => {},
  }),
}))
vi.mock('../use-installer-fleet', () => ({ useInstallerFleet: () => ({}) }))
vi.mock('../BackendsStep', () => ({
  BackendsStep: ({ setStep }: { setStep: (step: string) => void }) =>
    createElement('button', { onClick: () => setStep('done') }, 'stub: work steps'),
}))
vi.mock('../ComfyStep', () => ({ ComfyStep: () => null }))
vi.mock('../ModelsStep', () => ({ ModelsStep: () => null }))
vi.mock('../EmbeddingsStep', () => ({ EmbeddingsStep: () => null }))

const { Onboarding } = await import('../Onboarding')
const { useSettingsStore } = await import('../../../stores/settingsStore')
const { DEFAULT_SETTINGS } = await import('../../../lib/constants')
const { sectionsFor } = await import('../../settings/settings-nav')
const {
  FINISH_LABEL, ONBOARDING_SECTIONS, PREFERENCE_ROWS, WHAT_IT_IS,
  howItWorksItems, quickStartSteps,
} = await import('../onboarding-guide')

const settings = () => useSettingsStore.getState().settings
const html = () => document.documentElement.classList
const text = () => document.body.textContent ?? ''
const press = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }))
const openWizard = () => render(createElement(Onboarding))
function goToClosingScreen() {
  press(/Get Started/i)
  press('stub: work steps')
}

beforeEach(() => {
  host.mac = false
  useSettingsStore.setState({ settings: { ...DEFAULT_SETTINGS, onboardingDone: false } })
  // What index.html ships: dark from the first frame.
  document.documentElement.className = 'dark'
})
afterEach(cleanup)

describe('all four sections are in the flow', () => {
  it('the welcome screen carries What it is, How it works and the preferences', () => {
    openWizard()
    for (const id of ['whatItIs', 'howItWorks', 'preferences'] as const) {
      expect(ONBOARDING_SECTIONS[id].screen).toBe('welcome')
      expect(screen.getByRole('heading', { name: ONBOARDING_SECTIONS[id].title })).toBeTruthy()
    }
    expect(text()).toContain(WHAT_IT_IS)
    for (const item of howItWorksItems(false)) expect(text()).toContain(item.body)
  })

  it('the quick start waits for the closing screen', () => {
    openWizard()
    expect(screen.queryByRole('heading', { name: ONBOARDING_SECTIONS.quickStart.title })).toBeNull()
    goToClosingScreen()
    expect(ONBOARDING_SECTIONS.quickStart.screen).toBe('done')
    expect(screen.getByRole('heading', { name: ONBOARDING_SECTIONS.quickStart.title })).toBeTruthy()
  })

  it('it is a numbered list of four steps, in order', () => {
    openWizard()
    goToClosingScreen()
    const items = within(screen.getByRole('list')).getAllByRole('listitem')
    expect(items.map((li) => li.textContent)).toEqual(
      quickStartSteps(false).map((step, i) => `${i + 1}${step.title}. ${step.body}`),
    )
    expect(quickStartSteps(false).map((s) => s.title)).toEqual([
      'Start chatting',
      'Generate images & video',
      'Adjust preferences & storage',
      'Revisit this guide',
    ])
  })

  it('the closing screen keeps the status sentence above the quick start', () => {
    openWizard()
    goToClosingScreen()
    const all = text()
    const status = all.indexOf('The LU Engine is ready. Install a model anytime from the Models tab.')
    expect(status).toBeGreaterThan(-1)
    expect(all.indexOf(ONBOARDING_SECTIONS.quickStart.title)).toBeGreaterThan(status)
  })
})

describe('the copy follows the platform', () => {
  const everything = (isMac: boolean) =>
    JSON.stringify([WHAT_IT_IS, howItWorksItems(isMac), quickStartSteps(isMac)])

  it('on a Mac it names Apple Silicon MLX and never ComfyUI', () => {
    expect(everything(true)).toContain('Apple Silicon MLX')
    expect(everything(true)).not.toMatch(/ComfyUI/i)
  })

  it('on Windows and Linux it names ComfyUI and never MLX', () => {
    expect(everything(false)).toContain('ComfyUI')
    expect(everything(false)).not.toMatch(/MLX|Apple Silicon/i)
  })

  it.each([
    [true, 'Apple Silicon MLX', /ComfyUI/i],
    [false, 'ComfyUI', /MLX/i],
  ])('and both screens really draw that copy (mac: %s)', (mac, named, absent) => {
    host.mac = mac
    openWizard()
    expect(text()).toContain(named)
    expect(text()).not.toMatch(absent)
    goToClosingScreen()
    expect(text()).toContain(named)
    expect(text()).not.toMatch(absent)
  })

  it('it does not promise what the app does not do: LU sends an anonymous counter', () => {
    // api/funnel.ts counts presses of the Cloud switch. Settings once said
    // "No telemetry" next to that counter; the first screen must not.
    for (const isMac of [true, false]) {
      expect(everything(isMac)).not.toMatch(/(zero|no) telemetry|nothing (is sent|leaves)|100% (local|private)/i)
    }
  })
})

describe('the preferences are real settings', () => {
  it('every row writes exactly one key, and that key exists in DEFAULT_SETTINGS', () => {
    expect(PREFERENCE_ROWS.map((r) => r.key)).toEqual(['theme', 'enterKey', 'cloudTeasersEnabled'])
    for (const row of PREFERENCE_ROWS) {
      expect(Object.keys(DEFAULT_SETTINGS)).toContain(row.key)
      for (const option of row.options) expect(Object.keys(option.patch)).toEqual([row.key])
    }
  })

  it('a fresh install shows dark, Enter sends, Cloud features shown', () => {
    openWizard()
    for (const name of ['Dark', 'Sends', 'Show']) {
      expect(screen.getByRole('button', { name }).getAttribute('aria-pressed'), name).toBe('true')
    }
    for (const name of ['Light', 'New line', 'Hide']) {
      expect(screen.getByRole('button', { name }).getAttribute('aria-pressed'), name).toBe('false')
    }
  })

  it.each(PREFERENCE_ROWS.flatMap((row) => row.options.map((option) => [option.label, row, option] as const)))(
    'clicking %s writes it to the settings store and marks it as the choice',
    (label, row, option) => {
      openWizard()
      press(label)
      expect(settings()[row.key]).toEqual(option.patch[row.key])
      const group = within(screen.getByRole('group', { name: row.label }))
      for (const other of row.options) {
        const button = group.getByRole('button', { name: other.label })
        expect(button.getAttribute('data-active')).toBe(String(other.label === label))
        expect(button.className).toContain('lu-control')
      }
    },
  )

  // The wizard's own window has no AppShell, which is where the class on
  // <html> is normally set. Without the wizard doing it, Light is a white
  // screen with `.lu-control` and every `dark:` variant still drawn for dark.
  it('the theme reaches the class on <html>, both ways', () => {
    openWizard()
    expect(html().contains('dark')).toBe(true)
    press('Light')
    expect(html().contains('light')).toBe(true)
    expect(html().contains('dark')).toBe(false)
    press('Dark')
    expect(html().contains('dark')).toBe(true)
    expect(html().contains('light')).toBe(false)
  })

  it('a light theme from an earlier run is applied on mount, before any click', () => {
    useSettingsStore.getState().updateSettings({ theme: 'light' })
    openWizard()
    expect(html().contains('light')).toBe(true)
    expect(html().contains('dark')).toBe(false)
  })

  it('and none of it needed a new useState', () => {
    const read = (name: string) => readFileSync(resolve(__dirname, '..', name), 'utf8')
    for (const file of ['onboarding-guide.ts', 'OnboardingIntro.tsx', 'OnboardingPreferences.tsx', 'OnboardingQuickStart.tsx']) {
      expect(read(file), file).not.toMatch(/useState|useReducer/)
    }
    // The shell keeps the three it had: step, pulledModels, handover.
    expect(read('Onboarding.tsx').match(/=\s*useState[<(]/g)).toHaveLength(3)
  })
})

describe('the closing button', () => {
  it('says Finish and still answers to "Get Started", as the only such button', () => {
    openWizard()
    expect(screen.getAllByRole('button', { name: /Get Started/i })).toHaveLength(1)
    goToClosingScreen()
    expect(FINISH_LABEL).toBe('Finish & Get Started')
    const buttons = screen.getAllByRole('button', { name: /Get Started/i })
    expect(buttons).toHaveLength(1)
    expect(buttons[0].textContent?.trim()).toBe(FINISH_LABEL)
    expect(buttons[0].className).toContain('lu-primary')
  })

  it('pressing it ends the onboarding', () => {
    openWizard()
    goToClosingScreen()
    expect(settings().onboardingDone).toBe(false)
    press(FINISH_LABEL)
    expect(settings().onboardingDone).toBe(true)
  })
})

describe('the quick start names controls that exist', () => {
  const src = (path: string) => readFileSync(resolve(__dirname, '..', '..', '..', path), 'utf8')
  const settingsPage = src('components/settings/SettingsPage.tsx')
  const flags = {
    gpuPicker: true, builtinExpert: true, comfyui: true, mlxMedia: true, agentMode: true,
    agentWorkflows: true, mediaTimeouts: true, chatTimeout: true, watchers: true,
  }
  const copy = JSON.stringify([...howItWorksItems(false), ...quickStartSteps(false)])

  it.each(['Create', 'Models', 'Settings'])('the header has %s', (label) => {
    expect(copy).toContain(label)
    expect(src('components/layout/Header.tsx')).toContain(`label: '${label}'`)
  })

  it('the model picker is in the message box', () => {
    expect(copy).toContain('Pick a model in the message box')
    expect(src('components/chat/ChatView.tsx')).toMatch(/composerModel=\{[\s\S]{0,500}<ModelSelector openUpward/)
  })

  it('Agent is a switch of that name', () => {
    expect(copy).toContain('Switch on Agent')
    expect(src('components/chat/AgentModeToggle.tsx')).toContain('<span>Agent</span>')
  })

  it('General holds Appearance, Privacy and Onboarding', () => {
    expect(settingsPage).toMatch(/id: 'general',\s*label: 'General'/)
    expect(sectionsFor('general', flags)).toEqual(expect.arrayContaining(['Appearance', 'Privacy', 'Onboarding']))
  })

  it('AI Backends holds Providers and Storage', () => {
    expect(copy).toContain('Settings → AI Backends → Storage')
    expect(settingsPage).toMatch(/id: 'backends',\s*label: 'AI Backends'/)
    expect(sectionsFor('backends', flags)).toEqual(expect.arrayContaining(['Providers', 'Storage']))
  })

  it('Settings → General → Onboarding → Re-run onboarding is the real way back', () => {
    expect(copy).toContain('Settings → General → Onboarding and press Re-run onboarding')
    expect(settingsPage).toMatch(/<Section title="Onboarding">[\s\S]{0,900}rerunOnboarding\(\)[\s\S]{0,400}>\s*Re-run onboarding\s*<\/button>/)
  })

  it('on a Mac, Create really asks for "Download & install" the first time', () => {
    expect(JSON.stringify(quickStartSteps(true))).toContain('Download & install')
    expect(src('components/create/experimental/Composer.tsx')).toContain('Set this up first: Download & install, above.')
  })
})
