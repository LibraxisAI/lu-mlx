// GH #161 (2026-10-12): a character trained for Z Image was picked under
// "Use character" while a Qwen image model was selected. The model stayed, the
// run left the character out with a line that was gone a second later, and
// the image showed somebody else. This file decides which installed model a
// local character runs on, and what a run says when it cannot.
import { TRAINER_BASE_FILES, parseLocalCharacterLora, parseLocalStyleLora } from '../api/trainer'
import { trainBase } from './train-bases'
import type { ClassifiedModel, ModelType } from '../api/comfyui'
import { knownLora } from './lora-stack'

type ListedModel = Pick<ClassifiedModel, 'name' | 'type'> & Partial<Pick<ClassifiedModel, 'loraFamily'>>

/** The model family a local character was trained for, with its label. */
export function characterFamily(file: string): { family: ModelType; label: string } | null {
  if (!parseLocalCharacterLora(file)) return null
  const known = knownLora(file)
  return known ? { family: known.family, label: known.familyLabel.replace('-', ' ') } : null
}

const fileOf = (name: string) => name.replace(/^.*[\\/]/, '').toLowerCase()
const squash = (name: string) => fileOf(name).replace(/[\s_-]+/g, '')

function qwen21Rank(name: string): number | null {
  const s = squash(name)
  if (!s.includes('qwenimage2.1') && !fileOf(name).includes('qwen_image_2_1')) return null
  if (s.includes('8bit') && !s.includes('turbo')) return 0
  if (s.includes('turbo')) return 1
  if (s.includes('4bit')) return 2
  return 3
}

/** The family a listed model belongs to for a character. A Mac lists FLUX.2
 *  Klein under Create's 1024 px value set ('sdxl', see `mlxModelType`) and
 *  names the family it runs LoRAs of (`loraFamily`); a FLUX.2 Klein
 *  character (3.1.4) runs on it. Elsewhere the listed type is the family. */
export function listedFamily(m: ListedModel): ModelType {
  return m.loraFamily ?? m.type
}

/**
 * The installed model a character runs on, or null when none of its family is
 * installed. The picked model stays when it already fits. Otherwise the file
 * the trainer trained on comes first, then any model of the family.
 */
export function characterBaseModel<T extends ListedModel>(file: string, list: T[], current: string): T | null {
  const trained = parseLocalCharacterLora(file) ?? parseLocalStyleLora(file)
  const family = trained && trainBase(trained.base).family
  if (!family) return null
  const fitting = list.filter((m) => listedFamily(m) === family)
  // 3.1.4: a family can hold more than the trained model (FLUX.2 dev beside
  // Klein 4B, Krea 2 Raw beside Turbo): the base's own file comes first.
  const base = trained.base
  if (base === 'zimage') {
    return fitting.find((m) => m.name === current)
      ?? fitting.find((m) => fileOf(m.name) === TRAINER_BASE_FILES[0].filename)
      ?? fitting[0]
      ?? null
  }
  if (base === 'qwenimage21') {
    const ranked = fitting.flatMap((m) => {
      const rank = qwen21Rank(m.name)
      return rank === null ? [] : [{ m, rank }]
    })
    const picked = ranked.find((row) => row.m.name === current)
    if (picked) return picked.m
    ranked.sort((a, b) => a.rank - b.rank)
    return ranked[0]?.m ?? null
  }
  const runsOn = trainBase(base).runsOn
  const isBase = (m: T) => fileOf(m.name).startsWith(runsOn) || squash(m.name).startsWith(squash(runsOn))
  return fitting.find((m) => m.name === current && isBase(m))
    ?? fitting.find(isBase)
    ?? fitting.find((m) => m.name === current)
    ?? fitting[0]
    ?? null
}

/**
 * Why a run with this character cannot start on this model, or null when it
 * can. A model the app could not classify is let through: that would be a
 * guess about the model.
 */
export function characterRunBlock(file: string, modelType: ModelType, installed: boolean, loraFamily?: ModelType): string | null {
  const family = characterFamily(file)
  const type = loraFamily ?? modelType
  if (!family || type === family.family || modelType === 'unknown') return null
  return installed
    ? `This character was trained for ${family.label}. Pick a ${family.label} model to use it.`
    : `This character was trained for ${family.label}, and no ${family.label} model is installed. Get one in the Model Manager to use it.`
}
