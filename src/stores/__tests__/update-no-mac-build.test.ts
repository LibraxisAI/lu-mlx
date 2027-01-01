/**
 * b3329156 removed the upstream updater on macOS. Waiting for the plugin to
 * report a missing Darwin target is already too late, even in browser dev.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const platform = vi.hoisted(() => ({ mac: true, tauri: true, linux: false }))
const check = vi.hoisted(() => vi.fn())
vi.mock('../../api/backend', () => ({
  isTauri: () => platform.tauri,
  isMacOS: () => platform.mac,
  isLinux: () => platform.linux,
  backendCall: vi.fn(async () => null),
  openExternal: vi.fn(),
}))
vi.mock('@tauri-apps/plugin-updater', () => ({ check }))
vi.mock('../../../package.json', () => ({ version: '3.1.6' }))

import { backendCall, openExternal } from '../../api/backend'
import { initUpdateChecker, useUpdateStore } from '../updateStore'

const key = 'lu-update-checker-v2'
const offer = {
  latestVersion: '3.1.8', updateAvailable: true, releaseNotes: 'Upstream notes',
  lastChecked: 123, autoDownload: true,
}
const disabled = {
  latestVersion: null, updateAvailable: false, releaseNotes: null,
  lastCheckFailed: false, isChecking: false, noBuildForPlatform: true,
  downloadStatus: 'idle', errorMessage: null, autoDownload: false,
  downloadProgress: 0, downloadedBytes: 0, totalBytes: 0, progressNote: null,
}

beforeEach(() => {
  vi.clearAllMocks()
  vi.stubGlobal('fetch', vi.fn())
  platform.mac = true
  platform.tauri = true
  platform.linux = false
  useUpdateStore.setState({
    ...offer, lastCheckFailed: true, noBuildForPlatform: false,
    downloadStatus: 'error', errorMessage: 'Check your connection',
    downloadProgress: 50, downloadedBytes: 50, totalBytes: 100, progressNote: 'Installing',
  })
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  localStorage.removeItem(key)
})

describe('Oh My LU on macOS', () => {
  it('discards a persisted 3.1.8 offer before notifying subscribers', async () => {
    useUpdateStore.setState({ updateAvailable: false, latestVersion: null })
    localStorage.setItem(key, JSON.stringify({ state: offer, version: 0 }))
    const observed: boolean[] = []
    const unsubscribe = useUpdateStore.subscribe((s) => observed.push(s.updateAvailable))
    await useUpdateStore.persist.rehydrate()
    unsubscribe()
    expect(observed).toEqual([false])
    expect(useUpdateStore.getState()).toMatchObject({ ...disabled, lastChecked: null })
  })

  it('cleans stored offers at startup without scheduling either check', () => {
    vi.useFakeTimers()
    initUpdateChecker()
    expect(vi.getTimerCount()).toBe(0)
    expect(JSON.parse(localStorage.getItem(key)!).state).toMatchObject({
      latestVersion: null, updateAvailable: false, releaseNotes: null,
    })
    expect(check).not.toHaveBeenCalled()
    expect(fetch).not.toHaveBeenCalled()
  })

  it.each([true, false])('checks locally even when forced (Tauri %s)', async (tauri) => {
    platform.tauri = tauri
    vi.useFakeTimers()
    await useUpdateStore.getState().checkForUpdate(true)
    expect(useUpdateStore.getState()).toMatchObject({ ...disabled, lastChecked: Date.now() })
    expect(check).not.toHaveBeenCalled()
    expect(fetch).not.toHaveBeenCalled()
  })

  it.each(['checkForUpdate', 'downloadUpdate', 'installAndRestart'] as const)(
    '%s clears stale state before probing or starting work', async (action) => {
      useUpdateStore.setState({ isChecking: true, downloadStatus: 'downloaded' })
      await useUpdateStore.getState()[action]()
      expect(useUpdateStore.getState()).toMatchObject(disabled)
      expect(backendCall).not.toHaveBeenCalled()
      expect(check).not.toHaveBeenCalled()
      expect(fetch).not.toHaveBeenCalled()
    },
  )

  it('opens only the fork releases', () => {
    useUpdateStore.getState().openReleasePage()
    expect(openExternal).toHaveBeenCalledExactlyOnceWith('https://github.com/LibraxisAI/oh-my-lu/releases')
  })
})

describe.each(['windows', 'linux'])('%s upstream control', (os) => {
  beforeEach(() => {
    platform.mac = false
    platform.linux = os === 'linux'
    useUpdateStore.setState({ lastChecked: null })
  })

  it('keeps the upstream releases URL', () => {
    useUpdateStore.getState().openReleasePage()
    expect(openExternal).toHaveBeenCalledExactlyOnceWith('https://github.com/purpledoubled/locally-uncensored/releases/latest')
  })

  it('still treats a missing plugin target as a failed check', async () => {
    check.mockRejectedValueOnce(`the platform \`${os}-x86_64\` was not found in the response \`platforms\` object`)
    await useUpdateStore.getState().checkForUpdate(true)
    expect(check).toHaveBeenCalledOnce()
    expect(useUpdateStore.getState()).toMatchObject({
      lastCheckFailed: true, noBuildForPlatform: false, lastChecked: null,
    })
  })
})
