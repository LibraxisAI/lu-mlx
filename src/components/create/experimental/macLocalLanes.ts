import type { CreateIntent } from '../../../stores/createStore'

interface MacLocalLane {
  rail: 'image' | 'video' | 'music'
  requirement: string
}

// Only lanes whose missing dependency can be installed from Models.
const lanes: Partial<Record<CreateIntent, MacLocalLane>> = {
  edit: { rail: 'image', requirement: 'an image model that supports editing' },
  animate: { rail: 'video', requirement: 'a video model that accepts a start image' },
  scene: { rail: 'video', requirement: 'an LTX-2.3 pack with motion control' },
  swap_character: { rail: 'video', requirement: 'an LTX-2.3 pack with motion control' },
  upscale: { rail: 'image', requirement: 'the SeedVR2 upscaler' },
  music: { rail: 'music', requirement: 'the ACE-Step 1.5 music engine' },
  extend: { rail: 'video', requirement: 'a video model that accepts a start image' },
  motion: { rail: 'video', requirement: 'an LTX-2.3 pack with motion control' },
  lipsync: { rail: 'video', requirement: 'a video model with talking character support' },
}

export function macLocalLane(id: CreateIntent, mlxOnly: boolean, hasMotionModel = false): MacLocalLane | undefined {
  // With the video pack already installed the missing dependency is the editor.
  if (mlxOnly && id === 'swap_character' && hasMotionModel) {
    return { rail: 'image', requirement: 'an image editor that accepts two images for Swap' }
  }
  return mlxOnly ? lanes[id] : undefined
}
