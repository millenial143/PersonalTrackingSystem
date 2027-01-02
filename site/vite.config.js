import { fileURLToPath } from 'node:url'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'
import { guideContent } from './guide-content.js'

const local = path => fileURLToPath(new URL(path, import.meta.url))

export default defineConfig({
  base: './',
  plugins: [react(), guideContent()],
  resolve: {
    dedupe: ['react', 'react-dom', '@tanstack/react-query', '@radix-ui/react-dialog', '@radix-ui/react-collapsible', 'lucide-react'],
    alias: [
      ...['core', 'webview', 'window'].map(module => ({
        find: '@tauri-apps/api/' + module,
        replacement: local('./src/desktop-demo/runtime.ts'),
      })),
    ],
  },
  build: {
    rolldownOptions: { input: { landing: local('./index.html'), desktopDemo: local('./desktop-demo.html') } },
  },
})
