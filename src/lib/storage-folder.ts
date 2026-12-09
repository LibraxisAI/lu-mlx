/**
 * What Settings → Storage says, kept apart from the component so every
 * sentence can be tested without a browser (Discord "Storage Management").
 */

import type { Drive, ItemGroup, ItemPlan, ItemReport, Place, PlaceId, StorageApplied, StoragePlan } from '../api/storage'
import { formatBytes } from './formatters'

/** The other rows of Settings → Storage, the Mac settings panel and the Mac
 *  lanes of the Model Manager read their state on mount; this tells them to
 *  read it again after the folder changed. */
export const STORAGE_CHANGED_EVENT = 'lu-storage-changed'

export const PLACE_LABEL: Record<PlaceId, string> = {
  models: 'Models (LU Engine)',
  comfyModels: 'ComfyUI models',
  gallery: 'Gallery',
  runtime: 'Voice engine and Python',
  'mlx:mflux': 'Image models (Apple MLX)',
  'mlx:mlx-video': 'Video models (Apple MLX)',
  'mlx:hf-home': 'Image model downloads (Apple MLX)',
  'mlx:loras': 'LoRAs',
  'mlx:mlx-lama': 'Erase model (Apple MLX)',
  'mlx:acestep': 'Music model (Apple MLX)',
  'mlx:mesh3d': '3D model (Apple MLX)',
  'mlx:mesh3d-sf3d': '3D model · Stable Fast 3D (Apple MLX)',
}

/** The short name of an MLX store inside a list ("image models, LoRAs"). */
const MLX_PART: Record<string, string> = {
  'mlx:mflux': 'image models',
  'mlx:mlx-video': 'video models',
  'mlx:hf-home': 'image model downloads',
  'mlx:loras': 'LoRAs',
  'mlx:mlx-lama': 'erase model',
  'mlx:acestep': 'music model',
  'mlx:mesh3d': '3D model',
  'mlx:mesh3d-sf3d': 'Stable Fast 3D model',
}

export const GROUP_LABEL: Record<ItemGroup, string> = {
  models: 'LU Engine models',
  comfyModels: 'ComfyUI models',
  mlxModels: 'Apple MLX models and LoRAs',
  gallery: 'Gallery pictures and videos',
  runtime: 'Voice engine, read-aloud voices and LU\'s Python',
}

/** What the gallery group holds on a Mac: its four output folders. */
const MAC_GALLERY_LABEL = 'Gallery pictures, videos, music and 3D'

/** The groups in the order the list shows them. */
export const GROUP_ORDER: ItemGroup[] = ['models', 'comfyModels', 'mlxModels', 'gallery', 'runtime']

function has<K extends string>(map: Record<K, string>, key: string): key is K {
  return Object.prototype.hasOwnProperty.call(map, key)
}

/** The label of a place. Never blank: an id a newer backend sends that this
 *  build does not know still reads as something. */
export function placeLabel(id: string): string {
  if (has(PLACE_LABEL, id)) return PLACE_LABEL[id]
  if (id.startsWith('mlx:')) return `${id.slice(4) || 'Other'} (Apple MLX)`
  return id || 'Other folder'
}

/** The label of a group of the plan or the report. Never blank either. */
export function groupLabel(group: string, mac = false): string {
  if (mac && group === 'gallery') return MAC_GALLERY_LABEL
  if (has(GROUP_LABEL, group)) return GROUP_LABEL[group]
  return group ? `Other files (${group})` : 'Other files'
}

/** The known groups in their order, then any group this build does not know,
 *  in the order the backend sent them, so nothing of a plan is dropped. */
function orderedGroups(present: readonly ItemGroup[]): ItemGroup[] {
  const extra: ItemGroup[] = []
  for (const g of present) {
    if (!GROUP_ORDER.includes(g) && !extra.includes(g)) extra.push(g)
  }
  return [...GROUP_ORDER, ...extra]
}

/** A path without its trailing separators ("/" stays "/"). */
function trimSep(path: string): string {
  const t = path.replace(/[\\/]+$/, '')
  return t || path
}

/** The folder a path returned by the backend sits in, for grouping rows. */
function parentOf(path: string): string {
  const p = trimSep(path)
  const i = Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\'))
  if (i < 0) return ''
  return i === 0 ? p.slice(0, 1) : p.slice(0, i)
}

/** One row of the places list on a Mac. */
export interface PlaceRow {
  key: string
  label: string
  path: string
  drive: Drive | null
  /** The place ids this row stands for. */
  ids: string[]
  /** What the row holds when it stands for several stores, else empty. */
  parts: string[]
}

function joinParts(parts: readonly string[]): string {
  if (parts.length <= 1) return parts[0] ?? ''
  return `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`
}

/** "image models, video models and LoRAs" for a row of several stores. */
export function placeRowParts(row: PlaceRow): string {
  return joinParts(row.parts)
}

/**
 * The places of a Mac as rows. The stores of the MLX engines that lie side by
 * side in one folder (the models folder, `<folder>/Models/<store>`) read as
 * one row with that folder, and when the LU Engine's models are that folder
 * too, as one row with them. A store that still lives somewhere else (its old
 * folder still holds its files) keeps a row of its own with its own path.
 * Only paths the backend returned are shown; none is made up here.
 */
export function macPlaceRows(places: readonly Place[], modelsRoot?: string | null): PlaceRow[] {
  const mlx = places.filter((p) => p.id.startsWith('mlx:'))
  let anchor = modelsRoot ? trimSep(modelsRoot) : ''
  if (!anchor && mlx.length > 1) {
    const first = parentOf(mlx[0].path)
    if (first && mlx.every((p) => parentOf(p.path) === first)) anchor = first
  }
  const unified = anchor ? mlx.filter((p) => parentOf(p.path) === anchor) : []
  const collapse = unified.length >= 2
  const unifiedIds = new Set(collapse ? unified.map((p) => p.id) : [])
  const lu = places.find((p) => p.id === 'models')
  const intoLu = collapse && !!lu && trimSep(lu.path) === anchor
  const mlxParts = unified.map((p) => MLX_PART[p.id] ?? placeLabel(p.id))

  const rows: PlaceRow[] = []
  let unifiedPlaced = false
  for (const p of places) {
    if (unifiedIds.has(p.id)) {
      if (unifiedPlaced || intoLu) continue
      unifiedPlaced = true
      rows.push({ key: 'mlx', label: 'Apple MLX models and LoRAs', path: anchor, drive: p.drive, ids: unified.map((u) => u.id), parts: mlxParts })
      continue
    }
    if (intoLu && p.id === 'models') {
      rows.push({
        key: 'models',
        label: 'Models (LU Engine and Apple MLX)',
        path: p.path,
        drive: p.drive,
        ids: ['models', ...unified.map((u) => u.id)],
        parts: ['LU Engine models', ...mlxParts],
      })
      continue
    }
    rows.push({ key: p.id, label: placeLabel(p.id), path: p.path, drive: p.drive, ids: [p.id], parts: [] })
  }
  return rows
}

/** The place with this id, or null. */
export function placeById(places: readonly Place[] | undefined, id: string): Place | null {
  return places?.find((p) => p.id === id) ?? null
}

/** "C:\ · 45.0 GB free of 931.5 GB · system drive" */
export function driveLine(drive: Drive | null): string {
  if (!drive) return 'Drive not found'
  const system = drive.system ? ' · system drive' : ''
  return `${drive.mount} · ${formatBytes(drive.free)} free of ${formatBytes(drive.total)}${system}`
}

/** Whether a place sits on the system drive, the thing the setting is for. */
export function onSystemDrive(drive: Drive | null): boolean {
  return !!drive?.system
}

export interface GroupSummary {
  group: ItemGroup
  files: number
  bytes: number
  crossBytes: number
  conflicts: number
  sameVolume: boolean
  items: ItemPlan[]
}

export function groupsOf(plan: StoragePlan): GroupSummary[] {
  const out: GroupSummary[] = []
  for (const group of orderedGroups(plan.items.map((i) => i.group))) {
    const items = plan.items.filter((i) => i.group === group)
    if (items.length === 0) continue
    out.push({
      group,
      items,
      files: items.reduce((n, i) => n + i.plan.files, 0),
      bytes: items.reduce((n, i) => n + i.plan.bytes, 0),
      crossBytes: items.reduce((n, i) => n + i.plan.crossBytes, 0),
      conflicts: items.reduce((n, i) => n + i.plan.conflicts, 0),
      sameVolume: items.every((i) => i.plan.sameVolume),
    })
  }
  return out
}

/** The ids the user unticked, from the groups that are off. */
export function skippedIds(plan: StoragePlan, off: Set<ItemGroup>): string[] {
  return plan.items.filter((i) => off.has(i.group)).map((i) => i.id)
}

function count(n: number, one: string, many: string): string {
  return `${n} ${n === 1 ? one : many}`
}

/** The line under one group of the plan. `mac`: a Mac has a Trash only, and
 *  an MLX store moves whole. Without it the line is the one of Windows and
 *  Linux, unchanged. */
export function groupLine(g: GroupSummary, mac = false): string {
  const how = g.group === 'runtime'
    ? `copied, started once at the new place, then the old folders go to the ${mac ? 'Trash' : 'Recycle Bin or Trash'}`
    : mac && g.group === 'mlxModels'
      ? (g.sameVolume
        ? 'same drive, each store renamed in place as a whole, no copy'
        : 'each store copied whole to the new drive, checked, then removed from the old one')
    : g.sameVolume
      ? 'same drive, renamed in place, no copy'
      : 'copied to the new drive, checked, then removed from the old one'
  const what = g.group === 'runtime' ? formatBytes(g.bytes) : `${count(g.files, 'file', 'files')}, ${formatBytes(g.bytes)}`
  const kept = g.conflicts > 0 ? ` ${count(g.conflicts, 'file is', 'files are')} already in the new folder and stay in both places.` : ''
  return `${what}: ${how}.${kept}`
}

/** The space line of the plan, or null when nothing has to be copied. */
export function spaceLine(plan: StoragePlan, wantedCrossBytes: number): string | null {
  if (wantedCrossBytes === 0) return null
  const free = plan.drive ? formatBytes(plan.drive.free) : 'an unknown amount'
  const where = plan.drive?.mount ?? 'the new drive'
  return `The move copies ${formatBytes(wantedCrossBytes)} to ${where}, which has ${free} free.`
}

/** Bytes that cross drives for the groups that are on. */
export function wantedCrossBytes(plan: StoragePlan, off: Set<ItemGroup>): number {
  return plan.items.filter((i) => !off.has(i.group)).reduce((n, i) => n + i.plan.crossBytes, 0)
}

/** LU keeps this much free on the drive after a move (SPARE_BYTES in storage.rs). */
export const SPARE_BYTES = 2 * 1024 * 1024 * 1024

export function enoughSpace(plan: StoragePlan, wanted: number): boolean {
  if (!plan.drive) return true
  return plan.drive.free >= wanted + SPARE_BYTES
}

/** What the confirmation says before a single file moves. `mac` adds what a
 *  Mac moves on top (the MLX stores, the gallery); without it the text is
 *  the one of Windows and Linux, unchanged. */
export function moveConfirmText(plan: StoragePlan, onWindows: boolean, mac = false): string {
  const bin = onWindows ? 'Recycle Bin' : 'Trash'
  const stops = plan.stops.length ? `LU stops ${plan.stops.join(' and ')} first; ${plan.stops.length === 1 ? 'it starts' : 'they start'} again the next time you use ${plan.stops.length === 1 ? 'it' : 'them'}. ` : ''
  if (mac) {
    return `${stops}Files on the same drive are renamed. Files going to another drive are copied, checked, and only then removed from the old place, so every file is always in one place at least. Each Apple MLX store (image, video, music and 3D models, LoRAs) moves as a whole, so an engine never reads half of its models from one folder and half from another. A file that is already in the new folder is never replaced, both copies stay. Nothing else is deleted. An emptied gallery folder points to the new one, so pictures you made before keep opening. The voice engine and LU's Python are copied, started once from the new folder, and then the old folders go to the Trash. A large move can take a while; you can cancel between files.`
  }
  return `${stops}Files on the same drive are renamed. Files going to another drive are copied, checked, and only then removed from the old place, so every file is always in one place at least. A file that is already in the new folder is never replaced, both copies stay. Nothing else is deleted, and empty old folders stay. The voice engine and LU's Python are copied, started once from the new folder, and then the old folders go to the ${bin}. A large move can take a while; you can cancel between files.`
}

/** One line per moved group, after the move. `mac` names the Mac's gallery
 *  by its four folders; without it the lines are those of Windows and Linux. */
export function reportLines(applied: StorageApplied, mac = false): string[] {
  const lines: string[] = []
  for (const group of orderedGroups(applied.moved.map((m) => m.group))) {
    if (group === 'runtime') continue
    const reports: ItemReport[] = applied.moved.filter((m) => m.group === group)
    if (reports.length === 0) continue
    const moved = reports.reduce((n, r) => n + r.report.movedFiles, 0)
    const bytes = reports.reduce((n, r) => n + r.report.movedBytes, 0)
    const kept = reports.reduce((n, r) => n + r.report.kept, 0)
    const failed = reports.reduce((n, r) => n + r.report.failedCount, 0)
    let line = `${groupLabel(group, mac)}: ${count(moved, 'file', 'files')} moved (${formatBytes(bytes)}).`
    if (kept) line += ` ${count(kept, 'file was', 'files were')} already there and ${kept === 1 ? 'stays' : 'stay'} in both places.`
    if (failed) line += ` ${count(failed, 'file stays', 'files stay')} at the old place: ${reports.flatMap((r) => r.report.failed).slice(0, 3).join('; ')}.`
    lines.push(line)
  }
  if (applied.cancelled) lines.push('Cancelled. What was not moved yet stays at the old place and keeps working.')
  return lines
}

/** Whether a report has anything that went wrong. */
export function reportHasProblems(applied: StorageApplied): boolean {
  return applied.moved.some((m) => m.report.failedCount > 0) || applied.runtime.some((r) => r.status !== 'moved')
}

/** The progress line while a move runs. */
export function progressLine(done: number, total: number, file: string): string {
  const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0
  return `Moving ${formatBytes(done)} of ${formatBytes(total)} (${pct} %)${file ? ` · ${file}` : ''}`
}

/** What the folder becomes, one line per part. `mac`: the models folder holds
 *  the LU Engine's models and the Apple MLX stores side by side, and the
 *  gallery holds pictures, videos, music and 3D. Without it the lines are
 *  those of Windows and Linux, unchanged. */
export function layoutLines(plan: StoragePlan, mac = false): string[] {
  if (mac) {
    return [
      `Models (LU Engine, Apple MLX and LoRAs): ${plan.modelsDir}`,
      plan.galleryDir ? `Gallery (pictures, videos, music, 3D): ${plan.galleryDir}` : 'Gallery: stays on this Mac',
      plan.shared ? 'Voice engine and Python: stay on this Mac' : `Voice engine and Python: ${plan.runtimeDir}`,
    ]
  }
  const lines = [`Models: ${plan.modelsDir}`]
  if (plan.galleryDir) lines.push(`Gallery: ${plan.galleryDir}`)
  // W69: in a shared folder the Python and the voice engine stay on this
  // computer, they are built for it.
  lines.push(plan.shared ? 'Voice engine and Python: stay on this computer' : `Voice engine and Python: ${plan.runtimeDir}`)
  return lines
}

/** W69: "Also used by STUDIO (today) and LAPTOP (3 days ago)." */
export function sharedWithLine(computers: readonly { name: string; seen: number }[], nowSecs: number = Date.now() / 1000): string | null {
  if (computers.length === 0) return null
  const when = (seen: number) => {
    const days = Math.floor((nowSecs - seen) / 86400)
    return days <= 0 ? 'today' : days === 1 ? 'yesterday' : `${days} days ago`
  }
  const parts = computers.map((c) => `${c.name} (${when(c.seen)})`)
  const list = parts.length === 1 ? parts[0] : `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`
  return `Also used by ${list}.`
}
