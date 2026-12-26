<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { post } from '../lib/api'
  import { app, load } from '../lib/store.svelte'
  import { canPasskey, passkeyLogin } from '../lib/passkey'
  let { recovering = $bindable() }: { recovering: boolean } = $props()
  let setup = $state(app.setup), step = $state(1), name = $state(localStorage.getItem('pb-name') ?? ''), password = $state(''), code = $state(new URLSearchParams(location.search).get('code') ?? ''), totp = $state('')
  let qr = $state(''), secret = $state(''), codes = $state<string[]>([]), err = $state(''), busy = $state(false)
  const act = (f: () => Promise<void>) => async (e?: Event) => { e?.preventDefault(); busy = true; err = ''; try { await f() } catch (x: any) { err = x.name === 'NotAllowedError' ? 'The passkey was not used.' : x.message } busy = false }
  const enter = async () => { localStorage.setItem('pb-name', name.trim()); await load() }
  const login = act(async () => { await post('login', { name, password, totp: totp.trim() }); await enter() })
  const key = act(async () => { await passkeyLogin(name); await enter() })
  const begin = act(async () => { const r = await post('enrol', { code: code.trim(), name, password }); qr = r.qr; secret = r.secret; step = 2; totp = '' })
  const finish = act(async () => { recovering = true; try { const r = await post('enrol/finish', { code: code.trim(), totp: totp.trim() }); codes = r.recovery; step = 3 } catch (x) { recovering = false; throw x } })
  const save = () => { const a = document.createElement('a'); a.href = URL.createObjectURL(new Blob([`Print Bay recovery codes for ${name}\nEach works once in place of the 6-digit code.\n\n${codes.join('\n')}\n`])); a.download = 'print-bay-recovery-codes.txt'; a.click() }
</script>
<div class="wrap">
  <div class="cap">DWG PB-001 / Access</div>
  <h1>Print Bay</h1>
  <div class="panel stack">
    {#if step === 3}
      <h2>Save your recovery codes</h2>
      <p class="soft">Each one works once if you lose your phone. They are not shown again.</p>
      <div class="codes num">{#each codes as c}<span>{c}</span>{/each}</div>
      <button onclick={save}>Download codes</button>
      <button class="main" onclick={() => { recovering = false; enter() }}>I saved them, open Print Bay</button>
    {:else if step === 2}
      <h2>Add the second step</h2>
      <p class="soft">Scan this with an authenticator app, then type the 6-digit code it shows.</p>
      <div class="qr">{@html qr}</div>
      <p class="small soft">On this phone already? Copy this key into the app instead: <button class="link num key" onclick={() => navigator.clipboard?.writeText(secret)}>{secret}</button></p>
      <form class="stack" onsubmit={finish}>
        <label><span>6-digit code</span><input class="num" bind:value={totp} inputmode="numeric" autocomplete="one-time-code" maxlength="6" required></label>
        {#if err}<p class="err" role="alert">{err}</p>{/if}
        <button class="main" disabled={busy}>Finish</button>
      </form>
    {:else if setup}
      <h2>{app.setup ? 'Create the first account' : 'Create your account'}</h2>
      <form class="stack" onsubmit={begin}>
        <label><span>Setup code</span><input class="num" bind:value={code} autocapitalize="characters" autocomplete="off" required placeholder="XXXXX-XXXXX"></label>
        {#if app.setup}<p class="small soft">Print Bay writes this code in its log the first time it starts.</p>{/if}
        <label><span>Name</span><input bind:value={name} autocomplete="username" autocapitalize="off" maxlength="40" required></label>
        <label><span>Password, at least 10 characters</span><input type="password" bind:value={password} autocomplete="new-password" minlength="10" required></label>
        {#if err}<p class="err" role="alert">{err}</p>{/if}
        <button class="main" disabled={busy}>Next</button>
      </form>
      {#if !app.setup}<button class="link" onclick={() => { setup = false; err = '' }}>I already have an account</button>{/if}
    {:else}
      <h2>Sign in</h2>
      <form class="stack" onsubmit={login}>
        <label><span>Name</span><input bind:value={name} autocomplete="username" autocapitalize="off" required></label>
        <label><span>Password</span><input type="password" bind:value={password} autocomplete="current-password" required></label>
        <label><span>6-digit code or recovery code</span><input class="num" bind:value={totp} autocomplete="one-time-code" autocapitalize="characters" required></label>
        {#if err}<p class="err" role="alert">{err}</p>{/if}
        <button class="main" disabled={busy}>Sign in</button>
        {#if app.passkeys && canPasskey()}<button type="button" disabled={busy || !name.trim()} onclick={() => key()}>Use a passkey</button>{/if}
      </form>
      <button class="link" onclick={() => { setup = true; err = '' }}>I have a setup code</button>
    {/if}
  </div>
</div>
<style>
  .wrap { max-width: 440px; margin: 0 auto; padding: calc(8vh + var(--top)) 16px 40px; display: grid; gap: 16px; } .wrap > * { min-width: 0; }
  .qr { background: #fff; padding: 12px; width: 220px; justify-self: center; } .qr :global(svg) { display: block; width: 100%; height: auto; }
  .codes { display: grid; grid-template-columns: 1fr 1fr; gap: 8px 16px; font-size: 16px; } .key { word-break: break-all; text-align: left; font-family: var(--mono); min-height: 0; padding: 0; }
</style>
