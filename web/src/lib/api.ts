// SPDX-License-Identifier: AGPL-3.0-or-later
export class ApiError extends Error { constructor(m: string, public status: number) { super(m) } }
type Body = object | FormData | undefined
let lost = () => {}
export const onSignedOut = (f: () => void) => { lost = f }
export async function api<T = any>(method: string, path: string, body?: Body): Promise<T> {
  let r: Response
  try {
    r = await fetch('/api/' + path, { method, credentials: 'same-origin', headers: body && !(body instanceof FormData) ? { 'content-type': 'application/json' } : undefined, body: body instanceof FormData ? body : body && JSON.stringify(body) })
  } catch { throw new ApiError('Could not reach Print Bay. Check your connection.', 0) }
  const j = await r.json().catch(() => null)
  if (r.ok) return j
  if (r.status === 401) lost()
  throw new ApiError(j?.error ?? (r.status === 401 ? 'You have been signed out.' : r.status === 413 ? 'That file is too big.' : `Something went wrong (${r.status}).`), r.status)
}
export const get = <T = any>(p: string) => api<T>('GET', p)
export const post = <T = any>(p: string, b: object = {}) => api<T>('POST', p, b)
export function upload(path: string, file: File, progress: (f: number) => void): Promise<any> {
  return new Promise((ok, no) => {
    const x = new XMLHttpRequest(), f = new FormData()
    f.append('file', file, file.name)
    x.upload.onprogress = e => progress(e.loaded / (e.total || 1))
    x.onload = () => { let j: any; try { j = JSON.parse(x.responseText) } catch { } if (x.status === 200) ok(j); else { if (x.status === 401) lost(); no(new ApiError(j?.error ?? (x.status === 413 ? 'That file is too big.' : 'The upload failed.'), x.status)) } }
    x.onerror = () => no(new ApiError('The upload was interrupted.', 0))
    x.open('POST', '/api/' + path); x.send(f)
  })
}
