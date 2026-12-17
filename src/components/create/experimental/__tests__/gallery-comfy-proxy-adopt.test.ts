import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

vi.hoisted(() => {
  const map = new Map<string, string>()
  const ls = {
    getItem: (k: string) => (map.has(k) ? map.get(k)! : null),
    setItem: (k: string, v: string) => { map.set(k, String(v)) },
    removeItem: (k: string) => { map.delete(k) },
    clear: () => { map.clear() },
    key: (i: number) => [...map.keys()][i] ?? null,
    get length() { return map.size },
  }
  ;(globalThis as unknown as { localStorage: unknown }).localStorage = ls
  const g = globalThis as unknown as { window?: Record<string, unknown> }
  g.window = Object.assign(g.window ?? {}, { localStorage: ls })
})

vi.mock('../../../../api/comfyui', () => ({
  getImageUrl: vi.fn((
    filename: string,
    subfolder?: string,
    type: string = 'output',
  ) =>
    `http://127.0.0.1:8188/view?filename=${filename}&subfolder=${subfolder ?? ''}&type=${type}`),
  checkComfyConnection: vi.fn(async () => false),
}))

vi.mock('../../../../api/cloud/jobs', () => ({
  refreshResultUrl: vi.fn(),
  resolveResultUrl: vi.fn(),
}))

vi.mock('../../../../api/backend', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../../api/backend')>()),
  isTauri: () => true,
  fetchLocalhostBytes: vi.fn(),
  backendCall: vi.fn(),
}))

import { fetchGalleryItemBlob } from '../galleryUrl'
import { backendCall, fetchLocalhostBytes } from '../../../../api/backend'
import type { GalleryItem } from '../../../../stores/createStore'

const PNG_BYTES = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])

const comfyItem: GalleryItem = {
  id: 'comfy-1',
  filename: 'ComfyUI_00042_.png',
  subfolder: 'cuts',
  type: 'image',
  prompt: 'portrait',
  negativePrompt: '',
  model: 'z-image',
  modelType: 'zimage',
  seed: 1,
  steps: 8,
  cfgScale: 1,
  sampler: 'euler',
  scheduler: 'simple',
  width: 1024,
  height: 1024,
  batchSize: 1,
  createdAt: 1,
} as GalleryItem

describe('fetchGalleryItemBlob in Tauri (WKWebView CORS-blocked ComfyUI /view)', () => {
  let browserFetch: ReturnType<typeof vi.fn>

  beforeEach(() => {
    vi.mocked(fetchLocalhostBytes).mockReset()
    vi.mocked(backendCall).mockReset()
    browserFetch = vi.fn(async () => {
      throw new TypeError('Load failed')
    })
    vi.stubGlobal('fetch', browserFetch)
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('loads a ComfyUI gallery item via fetchLocalhostBytes without calling WebView fetch', async () => {
    vi.mocked(fetchLocalhostBytes).mockResolvedValueOnce(PNG_BYTES)

    const blob = await fetchGalleryItemBlob(comfyItem)
    expect(vi.mocked(fetchLocalhostBytes)).toHaveBeenCalledWith(
      'http://127.0.0.1:8188/view?filename=ComfyUI_00042_.png&subfolder=cuts&type=output',
    )
    expect(browserFetch).not.toHaveBeenCalled()
    expect(blob.type).toBe('image/png')
    expect(new Uint8Array(await blob.arrayBuffer())).toEqual(PNG_BYTES)
  })

  it('falls back to read_comfy_output on disk when ComfyUI is stopped', async () => {
    vi.mocked(fetchLocalhostBytes).mockRejectedValueOnce(new Error('proxy_localhost_stream: connection refused'))
    vi.mocked(backendCall).mockResolvedValueOnce(Buffer.from(PNG_BYTES).toString('base64') as never)

    const blob = await fetchGalleryItemBlob(comfyItem)
    expect(vi.mocked(backendCall)).toHaveBeenCalledWith('read_comfy_output', {
      filename: 'ComfyUI_00042_.png',
      subfolder: 'cuts',
    })
    expect(blob.type).toBe('image/png')
    expect(new Uint8Array(await blob.arrayBuffer())).toEqual(PNG_BYTES)
  })

  it('reports a missing ComfyUI output file instead of claiming ComfyUI is stopped on HTTP 404', async () => {
    vi.mocked(fetchLocalhostBytes).mockRejectedValueOnce(new Error('HTTP 404: Not Found'))

    await expect(fetchGalleryItemBlob(comfyItem)).rejects.toThrow(/no longer in your ComfyUI output folder/)
    expect(vi.mocked(backendCall)).not.toHaveBeenCalled()
  })

  it('shows the actionable offline ComfyUI error when both proxy and disk fallback fail', async () => {
    vi.mocked(fetchLocalhostBytes).mockRejectedValueOnce(new Error('proxy_localhost_stream: connection refused'))
    vi.mocked(backendCall).mockRejectedValueOnce(new Error('LU does not know the ComfyUI output folder.'))

    await expect(fetchGalleryItemBlob(comfyItem)).rejects.toThrow(/local ComfyUI output, which is not running right now/)
  })

  it('falls back to read_media_file on disk if a cached localPath blob URL was revoked', async () => {
    vi.mocked(backendCall).mockResolvedValueOnce(Buffer.from(PNG_BYTES).toString('base64') as never)
    const mlxItem: GalleryItem = {
      ...comfyItem,
      id: 'mlx-1',
      filename: 'mlx-1.png',
      dataUrl: 'blob:tauri://localhost/revoked-uuid',
      localPath: '/renders/mlx-1.png',
    }

    const blob = await fetchGalleryItemBlob(mlxItem)
    expect(vi.mocked(backendCall)).toHaveBeenCalledWith('read_media_file', { path: '/renders/mlx-1.png' })
    expect(blob.type).toBe('image/png')
    expect(new Uint8Array(await blob.arrayBuffer())).toEqual(PNG_BYTES)
  })
})
