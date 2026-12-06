import { useEffect, useRef, useState } from 'react'
import { withDetail } from '../../lib/error-text'
import { backendCall } from '../../api/backend'
import { STORAGE_CHANGED_EVENT } from '../../lib/storage-folder'

/**
 * Where LU stores heavy models (MLX weights, built-in GGUFs, HF cache).
 *
 * This is NOT the LU Engine GGUF folder (`hfDownloadPathOverride`). Rust
 * `configured_models_root()` reads `models_root` from config.json, then
 * `LU_MODELS_ROOT`. Empty here removes the key so callers fall back to their
 * per-feature defaults.
 *
 * On a Mac, choosing a folder in Settings → Storage writes `models_root`
 * along with it (`choose_in` in storage.rs). This row then reads it again
 * (STORAGE_CHANGED_EVENT), and a path typed here but never committed is not
 * written over it when the page closes: the folder just chosen wins.
 */
export function ModelsRootSetting() {
  const [draft, setDraft] = useState('')
  const [saved, setSaved] = useState('')
  const [pickError, setPickError] = useState<string | null>(null)
  const [saveError, setSaveError] = useState<string | null>(null)
  /** The value came from Settings → Storage, not from this row. */
  const [synced, setSynced] = useState(false)
  const pendingPath = useRef<string | null>(null)
  /** The field has the focus: a re-read leaves what is being typed alone. */
  const editing = useRef(false)

  useEffect(() => {
    let alive = true
    const read = (fromStorage: boolean) => {
      void backendCall<{ path: string | null }>('get_models_root')
        .then((r) => {
          if (!alive) return
          const path = typeof r?.path === 'string' ? r.path : ''
          setSaved(path)
          if (!editing.current) setDraft(path)
          if (fromStorage) setSynced(path !== '')
        })
        .catch((e) => {
          if (alive) setSaveError(withDetail('Could not read the models folder from config.json.', e))
        })
    }
    read(false)
    const onStorageChanged = () => {
      // The storage folder just set `models_root`. A path typed here and not
      // committed is stale now; the close of the page must not write it back.
      pendingPath.current = null
      read(true)
    }
    window.addEventListener(STORAGE_CHANGED_EVENT, onStorageChanged)
    return () => {
      alive = false
      window.removeEventListener(STORAGE_CHANGED_EVENT, onStorageChanged)
    }
  }, [])

  async function commit(next: string) {
    pendingPath.current = null
    const trimmed = next.trim()
    if (trimmed === saved) return
    setSaveError(null)
    setSynced(false)
    try {
      const r = await backendCall<{ status: string; path: string | null }>('set_models_root', { path: trimmed })
      const path = typeof r?.path === 'string' ? r.path : ''
      setDraft(path)
      setSaved(path)
    } catch (e) {
      setSaveError(withDetail('Could not save the models folder.', e))
    }
  }

  function typePath(next: string) {
    setDraft(next)
    pendingPath.current = next
  }

  useEffect(() => () => {
    const owed = pendingPath.current
    pendingPath.current = null
    if (owed === null) return
    const trimmed = owed.trim()
    if (trimmed === saved) return
    void backendCall('set_models_root', { path: trimmed }).catch(() => { /* unmount */ })
  }, [saved])

  async function pickFolder() {
    setPickError(null)
    try {
      const chosen = await backendCall<string | null>('pick_folder')
      if (chosen) {
        setDraft(chosen)
        await commit(chosen)
      }
    } catch (e) {
      setPickError(withDetail('The folder picker did not open. Type or paste the path into the field instead.', e))
    }
  }

  return (
    <div className="space-y-2 py-1">
      <p className="t-micro font-semibold text-gray-700 dark:text-gray-300">Models folder</p>
      <div className="t-micro text-gray-500 leading-relaxed">
        Root for heavy local models: MLX image/video weights, the built-in GGUF folder, and the Hugging Face cache (`hf-home`). Leave it empty to use LU&apos;s own folders. This is not the LU Engine GGUF folder below.
      </div>
      <div className="flex items-center gap-2">
        <input
          type="text"
          value={draft}
          onChange={(e) => typePath(e.target.value)}
          onFocus={() => { editing.current = true }}
          onBlur={() => { editing.current = false; void commit(draft) }}
          onKeyDown={(e) => { if (e.key === 'Enter') void commit(draft) }}
          placeholder="Empty = LU's own folders"
          aria-label="Models folder"
          className="flex-1 px-2 py-1 rounded bg-transparent border border-white/8 t-mono text-gray-700 dark:text-gray-300 focus:outline-none focus:border-white/20"
        />
        <button
          onClick={() => { void pickFolder() }}
          className="px-2.5 py-1 rounded-md t-micro font-medium bg-white dark:bg-white/10 text-gray-800 dark:text-white hover:bg-gray-100 dark:hover:bg-white/15 border border-gray-200 dark:border-white/15 transition-colors"
        >
          Browse
        </button>
      </div>
      {synced && draft.trim() === saved && (
        <p className="t-micro text-gray-500 leading-relaxed" data-testid="models-root-synced">Set together with the storage folder above.</p>
      )}
      {pickError && <p role="alert" className="t-micro text-red-400 leading-relaxed">{pickError}</p>}
      {saveError && <p role="alert" className="t-micro text-red-400 leading-relaxed">{saveError}</p>}
    </div>
  )
}
