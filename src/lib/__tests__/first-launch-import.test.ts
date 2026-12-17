// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from 'vitest'

beforeEach(() => {
  localStorage.clear()
  vi.resetModules()
})

it('probes once on a fresh profile and preserves only the fork onboarding marker', async () => {
  const { importFirstLaunchProfile, restoredSettings } = await import('../first-launch-import')
  const call = vi.fn().mockResolvedValueOnce({ available: true })
    .mockResolvedValueOnce({ copied: ['store_backup.json'], refused: [] })
  await importFirstLaunchProfile(call)
  await importFirstLaunchProfile(call)
  expect(call.mock.calls).toEqual([['probe_first_launch_import'], ['import_first_launch_profile']])
  const blob = JSON.stringify({ state: { settings: { theme: 'light' } } })
  expect(restoredSettings(blob, false)).toBe(blob)
  expect(JSON.parse(restoredSettings(blob, true)).state.settings).toEqual({ theme: 'light', onboardingDone: true })
})

it('leaves restored profiles alone and skips missing or ineligible sources', async () => {
  const { importFirstLaunchProfile } = await import('../first-launch-import')
  const call = vi.fn().mockResolvedValue({ available: false })
  localStorage.setItem('lu-restore-complete', '1')
  await importFirstLaunchProfile(call)
  expect(call).not.toHaveBeenCalled()
  localStorage.clear()
  await importFirstLaunchProfile(call)
  expect(call.mock.calls).toEqual([['probe_first_launch_import']])
})
