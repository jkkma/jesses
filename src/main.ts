import { mount } from 'svelte';
import './app.css';

const { default: Root } = await (new URLSearchParams(window.location.search).get('window') ===
'quick-convert'
  ? import('./lib/features/convert/EncodeWindow.svelte')
  : import('./App.svelte'));
mount(Root, { target: document.getElementById('app')! });
