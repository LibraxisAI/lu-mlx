// Run in the main webview before the onboarding handover. This module must
// stay store-free: the wizard may still be writing its choices in another window.
type Invoke = <T>(command: string) => Promise<T>
let imported = false

export async function importFirstLaunchProfile(invoke: Invoke): Promise<void> {
  if (localStorage.getItem('lu-restore-complete') || imported) return
  const probe = await invoke<{ available: boolean }>('probe_first_launch_import')
  if (!probe.available) return
  const report = await invoke<{ copied: string[], refused: string[] }>('import_first_launch_profile')
  imported = report.copied.includes('store_backup.json')
  if (report.refused.length) console.warn('[LU] Some profile items were skipped', report.refused)
}

// The sanitized snapshot deliberately has no onboarding grant. Carry only the
// fresh fork marker so restoring settings cannot send the user through twice.
export function restoredSettings(blob: string, marker: boolean): string {
  if (!imported || !marker) return blob
  const parsed = JSON.parse(blob)
  if (!parsed?.state?.settings) return blob
  parsed.state.settings.onboardingDone = true
  return JSON.stringify(parsed)
}
