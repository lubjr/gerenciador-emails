import { mount } from 'svelte'
import App from './App.svelte'

const target = document.getElementById('app')
if (!target) {
  throw new Error('elemento #app não encontrado em index.html')
}

const app = mount(App, { target })

export default app
