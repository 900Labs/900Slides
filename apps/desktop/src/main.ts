import { mount } from 'svelte'
import App from './App.svelte'
import { registerSlideFonts } from './lib/slideFonts'

void registerSlideFonts()
const app = mount(App, {
  target: document.getElementById('app')!,
})

export default app
