// SPDX-License-Identifier: AGPL-3.0-or-later
import { post } from './api'
const P = () => (window as any).PublicKeyCredential
export const canPasskey = () => !!P()?.parseRequestOptionsFromJSON
export async function passkeyLogin(name: string) {
  const r = await post('login/passkey', { name })
  const c: any = await navigator.credentials.get({ publicKey: P().parseRequestOptionsFromJSON(r.options.publicKey) })
  return post('login/passkey/finish', { token: r.token, cred: c.toJSON() })
}
export async function passkeyAdd(label: string) {
  const r = await post('account/passkeys')
  const c: any = await navigator.credentials.create({ publicKey: P().parseCreationOptionsFromJSON(r.publicKey) })
  return post('account/passkeys/finish', { label, cred: c.toJSON() })
}
