// Where the Mac keeps its models, LoRAs and gallery, as Settings → Storage
// reads it (`storage_status` in commands/storage.rs). The settings panel of
// the MLX engines and the Mac lanes of the Model Manager show the same paths
// and drives the Storage section shows, read on mount and again whenever the
// storage folder changes (STORAGE_CHANGED_EVENT), so a move made there is in
// every other place at once. Desktop only: the browser build has no files of
// its own and gets `status: null` without an error.

import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '../api/backend'
import { storageStatus, type StorageStatus } from '../api/storage'
import { detailOf } from '../lib/error-text'
import { STORAGE_CHANGED_EVENT } from '../lib/storage-folder'

export interface MacStorage {
  /** False until the first reading has come back (or there is nothing to read). */
  loaded: boolean
  status: StorageStatus | null
  /** Why the places could not be read, or null. */
  error: string | null
  refresh: () => Promise<void>
}

export function useMacStorage(enabled: boolean = true): MacStorage {
  const desktop = enabled && isTauri()
  const [state, setState] = useState<{ loaded: boolean; status: StorageStatus | null; error: string | null }>(
    { loaded: !desktop, status: null, error: null },
  )
  // A reading that comes back after a newer one started is dropped.
  const seq = useRef(0)

  const refresh = useCallback(async () => {
    if (!desktop) return
    const mine = ++seq.current
    try {
      const status = await storageStatus()
      // An older backend or a stub may answer with nothing: no places then.
      if (mine === seq.current) setState({ loaded: true, status: status ?? null, error: null })
    } catch (e) {
      if (mine === seq.current) {
        setState((s) => ({ ...s, loaded: true, error: detailOf(e) || 'The storage folders could not be read.' }))
      }
    }
  }, [desktop])

  useEffect(() => {
    if (!desktop) return
    void refresh()
    const again = () => { void refresh() }
    window.addEventListener(STORAGE_CHANGED_EVENT, again)
    return () => window.removeEventListener(STORAGE_CHANGED_EVENT, again)
  }, [desktop, refresh])

  return { ...state, refresh }
}
