// SPDX-License-Identifier: AGPL-3.0-or-later
export type Status = 'offline' | 'idle' | 'busy' | 'printing' | 'paused' | 'complete' | 'cancelled' | 'error'
export interface Heater { id: string; name: string; kind: string; temp: number; target: number; max: number; power: number | null; settable: boolean }
export interface Tray { id: string; material: string; color: string; remain: number | null; active: boolean }
export interface State {
  status: Status; message: string; route: string
  job: { file: string; progress: number; layer: number | null; layers: number | null; elapsed: number; remaining: number | null; filament_mm: number; weight_g: number | null; thumb: string | null }
  heaters: Heater[]; sensors: { id: string; name: string; value: number; unit: string }[]
  fans: { id: string; name: string; speed: number; settable: boolean }[]; lights: { id: string; name: string; value: number; dimmable: boolean }[]
  pos: number[]; homed: string; limits: number[] | null; speed: number; speed_level: number | null; flow: number; z_offset: number
  ams: { id: string; name: string; humidity: number | null; temp: number | null; trays: Tray[] }[]
  problems: { code: string; text: string; url: string | null }[]
  macros: { name: string; desc: string; params: { name: string; default: string }[] }[]
  mesh: { profile: string; min: number[]; max: number[]; z: number[][] } | null
  objects: string[]; excluded: string[]; current_object: string | null
  filament: { name: string; detected: boolean; enabled: boolean }[]
  nozzle: number | null; power: boolean | null; cooling_off: boolean; offline_since: number | null; cut_print: boolean; last_shot: number | null
  caps: Record<string, boolean>; camera: boolean; risk: number | null; bed_clear: boolean
}
export interface Printer { id: string; name: string; model: string; kind: 'klipper' | 'bambu' | 'octoprint'; rotate: number; s: State }
export interface Filament { id: number; kind: string; color: string; g: number }
export interface FileRow { id: number; name: string; size: number; added: number; folder: string; meta: { kind: 'print' | 'model'; est_s: number; g: number; mm: number; layers: number; layer_h: number; printer: string; profile: string; filaments: Filament[]; plates: { n: number; est_s: number; g: number; filaments: Filament[] }[]; thumb: boolean } }
export interface Spool { id: number; name: string; material: string; color: string; price: number; weight_g: number; used_g: number; printer: string; slot: string; archived: boolean }
export interface Line { t: number; k: string; s: string }
export interface QItem { id: number; printer: string; file_id: number; file: string; not_before: number; copies: number; state: string; note: string; est_s: number; g: number; thumb: boolean }
