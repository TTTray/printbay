// SPDX-License-Identifier: AGPL-3.0-or-later
import '@fontsource/inter/latin-400.css'
import '@fontsource/inter/latin-600.css'
import '@fontsource/inter/latin-700.css'
import '@fontsource/jetbrains-mono/latin-400.css'
import './app.css'
import { mount } from 'svelte'
import App from './App.svelte'
mount(App, { target: document.getElementById('app')! })
