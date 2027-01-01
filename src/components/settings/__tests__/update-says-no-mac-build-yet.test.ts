/**
 * @vitest-environment jsdom
 *
 * b3329156 removed the upstream updater on macOS. Even a stale store
 * cannot turn the fork's manual DMG instructions into an install offer.
 */
import { describe, it, expect, afterEach, vi } from 'vitest'
import { createElement } from 'react'
import { render, screen, fireEvent, cleanup, act } from '@testing-library/react'

const platform = vi.hoisted(() => ({ mac: true }))
vi.mock('../../../api/backend', () => ({
  backendCall: vi.fn(async () => ({})),
  isTauri: () => true,
  isMacOS: () => platform.mac,
  isLinux: () => false,
  isWindows: () => !platform.mac,
  openExternal: vi.fn(),
  secretGet: vi.fn().mockRejectedValue(new Error('no keychain here')),
  secretSet: vi.fn(),
  secretDelete: vi.fn(),
}))

const { openExternal } = await import('../../../api/backend')
const { UpdateSection } = await import('../SettingsPage')
const { useUpdateStore } = await import('../../../stores/updateStore')

async function section(over: Record<string, unknown>) {
  useUpdateStore.setState({
    currentVersion: '3.0.5',
    latestVersion: null,
    updateAvailable: false,
    releaseNotes: null,
    isChecking: false,
    lastChecked: null,
    lastCheckFailed: false,
    noBuildForPlatform: false,
    dismissed: null,
    downloadStatus: 'idle',
    downloadProgress: 0,
    downloadedBytes: 0,
    totalBytes: 0,
    errorMessage: null,
    progressNote: null,
    installMethod: null,
    ...over,
  })
  render(createElement(UpdateSection))
  fireEvent.click(screen.getByText('Updates'))
  await act(async () => { await Promise.resolve() })
}

afterEach(() => {
  cleanup()
  platform.mac = true
})

describe('Oh My LU updates', () => {
  it('opens the fork releases and explains how to update without a check', async () => {
    await section({ noBuildForPlatform: true, lastChecked: Date.now() })
    expect(screen.getByText('v3.0.5')).toBeTruthy()
    expect(screen.getByText(/signed macOS DMG/)).toBeTruthy()
    expect(screen.queryByText('You are on the latest version.')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'View Oh My LU releases' }))
    expect(openExternal).toHaveBeenCalledExactlyOnceWith('https://github.com/LibraxisAI/oh-my-lu/releases')
  })

  it.each(['idle', 'downloaded', 'error'])('hides stale %s controls and failures', async (downloadStatus) => {
    await section({
      latestVersion: '3.1.8', updateAvailable: true, lastCheckFailed: true,
      downloadStatus, errorMessage: 'Check your connection and try again.',
    })
    expect(screen.getByText(/signed macOS DMG/)).toBeTruthy()
    expect(screen.queryByText(/3\.1\.8|Check your connection|Update available/)).toBeNull()
    expect(screen.queryByRole('checkbox')).toBeNull()
    expect(screen.queryByRole('button', { name: /Download Update|Restart Now|Retry|Check for updates/i })).toBeNull()
  })

  it('CONTROL: a failed check keeps its own sentence, word for word', async () => {
    platform.mac = false
    await section({ lastCheckFailed: true })

    expect(screen.getByTestId('update-check-failed').textContent)
      .toBe('Could not check for updates. Check your connection and try again.')
    expect(screen.queryByText(/signed macOS DMG/)).toBeNull()
  })

  it('CONTROL: a check that came through still gets the tick', async () => {
    platform.mac = false
    await section({ lastChecked: Date.now() })

    expect(screen.getByText('You are on the latest version.')).toBeTruthy()
    expect(screen.queryByText(/signed macOS DMG/)).toBeNull()
  })
})
