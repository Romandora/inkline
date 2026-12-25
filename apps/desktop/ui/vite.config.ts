import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// Tauri expects the dev server on port 1420 (tauri.conf.json build.devUrl).
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },
  build: {
    target: 'es2022',
    sourcemap: false,
  },
});
