// SPDX-License-Identifier: AGPL-3.0-or-later
// Store small, already-compressed copies so the server never spends time compressing.
import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { brotliCompressSync, constants, gzipSync } from 'node:zlib'
let all = 0
const go = d => { for (const f of readdirSync(d)) { const p = `${d}/${f}`; if (statSync(p).isDirectory()) go(p); else if (/\.(js|css|html|svg|webmanifest)$/.test(p)) { const b = readFileSync(p), z = brotliCompressSync(b, { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } }); writeFileSync(p + '.br', z); writeFileSync(p + '.gz', gzipSync(b, { level: 9 })); if (/\.(js|css|html)$/.test(p)) { all += z.length; console.log(p, (z.length / 1024).toFixed(1) + ' KB') } } } }
go('dist'); console.log('page code', (all / 1024).toFixed(1), 'KB')
