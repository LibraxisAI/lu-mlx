export const MLX_MODEL_PREFIX = 'MLX '

/** True when the given model name is a synthetic MLX image model. */
export function isMlxImageModel(name: string | null | undefined): boolean {
  return !!name && name.startsWith(MLX_MODEL_PREFIX)
}

/** A Swap edits the source frame and the character portrait together. */
export function mlxSwapEditor(images: readonly { name: string; editImages?: number }[]): boolean {
  return images.some((m) => isMlxImageModel(m.name) && (m.editImages ?? 0) >= 2)
}
