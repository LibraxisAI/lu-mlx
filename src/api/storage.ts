/**
 * Settings → Storage: one folder for everything LU downloads and makes
 * (Discord "Storage Management", 12.–17.10.2026). The rules live in Rust
 * (`commands/storage.rs`, `storage_move.rs`); this is the call surface.
 * Desktop only: the browser build has no files of its own to place.
 */

import { backendCall } from './backend'
import type { MoveOutcome } from './runtime-folder'

export interface Drive {
  mount: string
  free: number
  total: number
  /** The drive the system runs from (C: on Windows). */
  system: boolean
}

/** The stores of the Mac's MLX engines (`mac_stores_now` in storage.rs).
 *  Each one moves whole, never a part here and a part there. */
export type MlxPlaceId = 'mlx:mflux' | 'mlx:mlx-video' | 'mlx:hf-home' | 'mlx:loras' | 'mlx:mlx-lama' | 'mlx:acestep' | 'mlx:mesh3d' | 'mlx:mesh3d-sf3d'

/** Windows / Linux: `models`, `comfyModels`, `gallery`, `runtime`. A Mac:
 *  `models`, the `mlx:<store>` places, `gallery`, `runtime`. A newer backend
 *  may send an id this list does not know yet; `placeLabel` in
 *  lib/storage-folder names it anyway. */
export type PlaceId = 'models' | 'comfyModels' | 'gallery' | 'runtime' | MlxPlaceId

export interface Place {
  id: PlaceId
  path: string
  drive: Drive | null
}

/** W69: a computer that uses the same model folder, from its note there. */
export interface SharedComputer {
  id: string
  name: string
  /** Seconds since 1970 the note was last written. */
  seen: number
}

export interface StorageStatus {
  root: string | null
  /** W69: the folder is marked as shared with other computers. */
  shared: boolean
  /** The other computers that use the model folder. */
  sharedWith: SharedComputer[]
  /** This machine runs ComfyUI (not the Mac). */
  comfyHere: boolean
  comfyPath: string | null
  comfyDownloadsInModelFolder: boolean
  /** This machine runs the Mac's MLX engines, so their stores and the Mac
   *  gallery are places. Optional: an older backend does not send it. */
  mlxHere?: boolean
  /** `models_root` in config.json, where the MLX stores go, or null. */
  modelsRoot?: string | null
  places: Place[]
  moving: boolean
  example: string
}

export interface TreePlan {
  files: number
  bytes: number
  /** Bytes that have to be copied because the folder is on another drive. */
  crossBytes: number
  sameVolume: boolean
  /** Files already at the new place. They stay in both places. */
  conflicts: number
}

export type ItemGroup = 'models' | 'comfyModels' | 'mlxModels' | 'gallery' | 'runtime'

export interface ItemPlan {
  /** `luEngine`, `modelFolder`, `comfy:<key>`, `gallery`, `runtime:<kind>`;
   *  on a Mac also `mlx:<store>` (group `mlxModels`) and `gallery:<sub>`
   *  (`images`, `videos`, `music`, `3d`). */
  id: string
  group: ItemGroup
  from: string
  to: string
  plan: TreePlan
}

export interface StoragePlan {
  root: string
  modelsDir: string
  galleryDir: string | null
  runtimeDir: string
  items: ItemPlan[]
  crossBytes: number
  drive: Drive | null
  enoughSpace: boolean
  /** Why the move cannot start now. Choosing the folder for new files works anyway. */
  blocker: string | null
  /** What LU stops for the move. */
  stops: string[]
  /** W69: planned as shared (asked for, or other computers found there). */
  shared: boolean
  sharedWith: SharedComputer[]
}

export interface TreeReport {
  movedFiles: number
  movedBytes: number
  kept: number
  failed: string[]
  failedCount: number
  cancelled: boolean
}

export interface ItemReport {
  id: string
  group: ItemGroup
  from: string
  to: string
  report: TreeReport
}

export interface StorageApplied {
  root: string
  modelsDir: string
  galleryDir: string | null
  runtimeDir: string
  /** `models_root` as Rust wrote it with the folder (Mac), or null. Rust
   *  writes it together with the folder; nothing here writes it again. */
  modelsRoot?: string | null
  moved: ItemReport[]
  runtime: MoveOutcome[]
  stopped: string[]
  cancelled: boolean
}

export interface StorageProgress {
  id: string
  done: number
  total: number
  allDone: number
  allTotal: number
  file: string
}

export function storageStatus(): Promise<StorageStatus> {
  return backendCall<StorageStatus>('storage_status')
}

/** W69: which other computers use `folder` (the model folder). Also writes
 *  this computer's note there. Empty for a folder nobody else uses. */
export async function sharedFolderStatus(folder: string): Promise<{ folder: string; me: string; others: SharedComputer[] }> {
  return backendCall('shared_folder_status', { folder })
}

/** Creates the folder, changes nothing else. Rejects with a sentence. */
export function storagePlan(root: string, shared = false): Promise<StoragePlan> {
  return backendCall<StoragePlan>('storage_plan', { root, shared })
}

export function storageApply(root: string, moveFiles: boolean, skip: string[], shared = false): Promise<StorageApplied> {
  return backendCall<StorageApplied>('storage_apply', { root, moveFiles, skip, shared })
}

export function storageCancel(): Promise<boolean> {
  return backendCall<boolean>('storage_cancel')
}

/** Live progress of a move. Resolves to the function that stops listening. */
export async function onStorageProgress(handler: (p: StorageProgress) => void): Promise<() => void> {
  try {
    const { listen } = await import('@tauri-apps/api/event')
    return await listen<StorageProgress>('storage-move-progress', (event) => handler(event.payload))
  } catch {
    return () => {}
  }
}
