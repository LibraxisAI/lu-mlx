import { describe, expect, it } from 'vitest'
import type { Drive, ItemPlan, Place, StorageApplied, StoragePlan } from '../../api/storage'
import {
  groupLabel,
  groupsOf,
  layoutLines,
  macPlaceRows,
  moveConfirmText,
  placeLabel,
  placeRowParts,
  reportLines,
} from '../storage-folder'

const GB = 1024 ** 3
const SYS: Drive = { mount: '/', free: 80 * GB, total: 500 * GB, system: true }
const EXT: Drive = { mount: '/Volumes/Studio', free: 900 * GB, total: 2000 * GB, system: false }

describe('macOS MLX storage labels and row collapsing', () => {
  it('names every known MLX store and never returns blank for unknown future IDs', () => {
    expect(placeLabel('mlx:mflux')).toBe('Image models (Apple MLX)')
    expect(placeLabel('mlx:mesh3d')).toBe('3D model (Apple MLX)')
    expect(placeLabel('mlx:mesh3d-sf3d')).toBe('3D model · Stable Fast 3D (Apple MLX)')
    expect(placeLabel('mlx:loras')).toBe('LoRAs')
    expect(placeLabel('mlx:future-pack')).toBe('future-pack (Apple MLX)')
    expect(placeLabel('')).toBe('Other folder')
    expect(groupLabel('mlxModels')).toBe('Apple MLX models and LoRAs')
    expect(groupLabel('gallery', true)).toBe('Gallery pictures, videos, music and 3D')
    expect(groupLabel('gallery', false)).toBe('Gallery pictures and videos')
    expect(groupLabel('futureGroup')).toBe('Other files (futureGroup)')
  })

  it('collapses unified <Models>/* stores into one row while keeping an unmoved legacy store separate', () => {
    const places: Place[] = [
      { id: 'models', path: '/Volumes/Studio/LU/Models', drive: EXT },
      { id: 'mlx:mflux', path: '/Users/tester/Library/Application Support/lu-labs/mlx/mflux', drive: SYS },
      { id: 'mlx:mlx-video', path: '/Volumes/Studio/LU/Models/mlx-video', drive: EXT },
      { id: 'mlx:hf-home', path: '/Volumes/Studio/LU/Models/hf-home', drive: EXT },
      { id: 'mlx:loras', path: '/Volumes/Studio/LU/Models/loras', drive: EXT },
      { id: 'gallery', path: '/Volumes/Studio/LU/Gallery', drive: EXT },
      { id: 'runtime', path: '/Volumes/Studio/LU/Runtime', drive: EXT },
    ]
    const rows = macPlaceRows(places, '/Volumes/Studio/LU/Models')
    expect(rows.map((r) => [r.key, r.path])).toEqual([
      ['models', '/Volumes/Studio/LU/Models'],
      ['mlx:mflux', '/Users/tester/Library/Application Support/lu-labs/mlx/mflux'],
      ['gallery', '/Volumes/Studio/LU/Gallery'],
      ['runtime', '/Volumes/Studio/LU/Runtime'],
    ])
    expect(placeRowParts(rows[0])).toContain('LU Engine models')
    expect(placeRowParts(rows[0])).toContain('video models')
    expect(placeRowParts(rows[0])).toContain('LoRAs')
  })

  it('retains each media folder and its Finder place ID without the Models row', () => {
    const modelsRoot = '/Volumes/Studio/LU/Models'
    const places: Place[] = [
      { id: 'mlx:mflux', path: `${modelsRoot}/mflux`, drive: EXT },
      { id: 'mlx:hf-home', path: `${modelsRoot}/hf-home`, drive: EXT },
    ]
    expect(macPlaceRows(places, modelsRoot).map((row) => [row.path, row.ids])).toEqual([
      [`${modelsRoot}/mflux`, ['mlx:mflux']],
      [`${modelsRoot}/hf-home`, ['mlx:hf-home']],
    ])
  })

  it('retains unknown groups in groupsOf and keeps Windows/Linux output byte-identical when mac=false', () => {
    const extraItem = {
      id: 'future:weights',
      group: 'futureWeights' as ItemPlan['group'],
      from: '/Users/tester/old',
      to: '/Volumes/Studio/LU/Models/future',
      plan: { files: 2, bytes: 4 * GB, crossBytes: 4 * GB, sameVolume: false, conflicts: 0 },
    }
    const plan: StoragePlan = {
      root: '/Volumes/Studio/LU',
      modelsDir: '/Volumes/Studio/LU/Models',
      galleryDir: '/Volumes/Studio/LU/Gallery',
      runtimeDir: '/Volumes/Studio/LU/Runtime',
      drive: EXT,
      enoughSpace: true,
      blocker: null,
      shared: false,
      sharedWith: [],
      stops: ['the MLX image engine'],
      crossBytes: 24 * GB,
      items: [
        {
          id: 'mlx:mflux',
          group: 'mlxModels',
          from: '/Users/tester/Library/Application Support/lu-labs/mlx/mflux',
          to: '/Volumes/Studio/LU/Models/mflux',
          plan: { files: 8, bytes: 20 * GB, crossBytes: 20 * GB, sameVolume: false, conflicts: 0 },
        },
        extraItem,
      ],
    }
    const groups = groupsOf(plan)
    expect(groups.map((g) => g.group)).toEqual(['mlxModels', 'futureWeights'])
    expect(layoutLines(plan, true)[0]).toBe('Models (LU Engine, Apple MLX and LoRAs): /Volumes/Studio/LU/Models')
    expect(layoutLines(plan, false)[0]).toBe('Models: /Volumes/Studio/LU/Models')
    expect(moveConfirmText(plan, false, true)).toContain('Each Apple MLX store')

    const applied: StorageApplied = {
      root: '/Volumes/Studio/LU',
      modelsDir: '/Volumes/Studio/LU/Models',
      modelsRoot: '/Volumes/Studio/LU/Models',
      galleryDir: '/Volumes/Studio/LU/Gallery',
      runtimeDir: '/Volumes/Studio/LU/Runtime',
      moved: [
        {
          id: 'mlx:mflux',
          group: 'mlxModels',
          from: '/Users/tester/mflux',
          to: '/Volumes/Studio/LU/Models/mflux',
          report: { movedFiles: 8, movedBytes: 20 * GB, kept: 0, failed: [], failedCount: 0, cancelled: false },
        },
      ],
      runtime: [],
      stopped: [],
      cancelled: false,
    }
    expect(reportLines(applied, true)).toEqual(['Apple MLX models and LoRAs: 8 files moved (20.0 GB).'])
  })
})
