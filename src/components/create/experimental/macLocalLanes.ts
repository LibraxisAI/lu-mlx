import type { CreateIntent } from '../../../stores/createStore'

interface MacLocalLane {
  rail: 'image' | 'video' | 'music'
  requirement: string
}

// Only lanes whose missing dependency can be installed from Models.
// Edit and Animate retain their existing visibility rules.
const lanes: Partial<Record<CreateIntent, MacLocalLane>> = {
  upscale: { rail: 'image', requirement: 'the SeedVR2 upscaler' },
  music: { rail: 'music', requirement: 'the ACE-Step 1.5 music engine' },
  extend: { rail: 'video', requirement: 'a video model that accepts a start image' },
  motion: { rail: 'video', requirement: 'an LTX-2.3 pack with motion control' },
  lipsync: { rail: 'video', requirement: 'a video model with talking character support' },
}

export function macLocalLane(id: CreateIntent, mlxOnly: boolean) {
  return mlxOnly ? lanes[id] : undefined
}
