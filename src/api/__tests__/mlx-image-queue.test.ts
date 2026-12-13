import { afterEach, expect, it, vi } from 'vitest'
import { generateMlxImageDataUrl } from '../mlx-image'

const bridge = vi.hoisted(() => ({
  call: vi.fn(),
  unlisten: vi.fn(),
  event: undefined as undefined | ((e: { payload: { run: string, phase: string, position: number } }) => void),
}))
vi.mock('../mlx-invoke', () => ({ invokeMedia: bridge.call }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (_name: string, receive: typeof bridge.event) => {
    bridge.event = receive
    return bridge.unlisten
  },
}))

afterEach(() => vi.useRealTimers())

it('tracks only its own queue position and cancels that run while waiting', async () => {
  vi.useFakeTimers()
  let finish!: () => void
  let run = ''
  bridge.call.mockImplementation(async (command, args) => {
    if (command === 'mlx_status') return { installed: true, running: true }
    if (command === 'mlx_image_models') return []
    if (command === 'mlx_generate_progress') return { phase: 'queued', position: 2 }
    if (command === 'mlx_generate') {
      run = args.run
      await new Promise<void>((resolve) => { finish = resolve })
      return { image_base64: 'AA==' }
    }
  })
  const onQueue = vi.fn()
  const abort = new AbortController()
  const job = generateMlxImageDataUrl({ prompt: 'a still life' }, { onQueue, signal: abort.signal })
  await vi.advanceTimersByTimeAsync(0)
  expect(run).toBeTruthy()
  bridge.event!({ payload: { run: 'other', phase: 'queued', position: 4 } })
  expect(onQueue).not.toHaveBeenCalled()
  bridge.event!({ payload: { run, phase: 'queued', position: 3 } })
  expect(onQueue).toHaveBeenLastCalledWith(3)
  await vi.advanceTimersByTimeAsync(1000)
  expect(bridge.call).toHaveBeenCalledWith('mlx_generate_progress', { run })
  expect(onQueue).toHaveBeenLastCalledWith(2)
  abort.abort()
  expect(bridge.call).toHaveBeenCalledWith('mlx_generate_cancel', { run })
  finish()
  await job
  expect(bridge.unlisten).toHaveBeenCalledOnce()
})
