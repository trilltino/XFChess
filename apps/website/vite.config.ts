import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import path from 'path'

// In development /api goes to the devnet server, the one test builds use. Set
// XFCHESS_DEV_BACKEND=http://127.0.0.1:8090 to use a server running on this PC instead.
const devBackend = process.env.XFCHESS_DEV_BACKEND || 'https://xfchess.com'

// https://vite.dev/config/
export default defineConfig({
  plugins: [react()],
  // Use root-relative asset URLs; relative base paths break direct navigation
  // to nested routes.
  base: '/',
  resolve: {
    alias: {
      '/wasm/xfchess_wasm.js': path.resolve(__dirname, '../xfchess-wasm/pkg/xfchess_wasm.js'),
    },
  },
  server: {
    port: 5173,
    strictPort: true,
    fs: {
      allow: ['..', './pkg'],
    },
    proxy: {
      // Forward /api/** so the site's relative API URLs reach a backend in dev.
      '/api': {
        target: devBackend,
        changeOrigin: true,
        secure: true,
      },
    },
  },
  optimizeDeps: {
    exclude: ['xfchess-wasm'],
  },
  // Let the Privy dynamic import create its lazy chunk. A forced advancedChunks
  // group can pull the SDK into the entry graph; check emitted HTML script tags.
})
