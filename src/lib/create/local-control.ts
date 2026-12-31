import { isMlxImageModel } from '../mlx-model-name'
import { sceneLaneModels, type ClassifiedModel } from '../../api/comfyui'
import { swapLocalModels } from './swap-local'

/** A Swap edits the source frame and the character portrait together. */
export function mlxSwapEditor(images: readonly Pick<ClassifiedModel, 'editImages' | 'name'>[]): boolean {
  return images.some((m) => isMlxImageModel(m.name) && (m.editImages ?? 0) >= 2)
}

/** The motion list is empty until Union Control has finished installing.
 * Keep picker and setup card on the same list, including ComfyUI's narrower
 * model families on hosts where the MLX lane is absent. */
export function localControlModels(intent: 'scene' | 'swap_character', motion: ClassifiedModel[]) {
  const mlx = motion.filter((m) => m.mlxVideo?.motion)
  if (mlx.length) return mlx
  return intent === 'scene' ? sceneLaneModels(motion) : swapLocalModels(motion)
}
