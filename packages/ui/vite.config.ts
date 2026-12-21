import path from 'node:path';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

const daemonProxy = {
  '/api': {
    target: 'http://127.0.0.1:4720',
    changeOrigin: true
  },
  '/ws': {
    target: 'ws://127.0.0.1:4720',
    ws: true
  }
};

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      '@polyblue/shared': path.resolve(__dirname, '../shared/src/index.ts')
    }
  },
  server: {
    host: '0.0.0.0',
    port: 5173,
    allowedHosts: true,
    proxy: daemonProxy
  },
  preview: {
    host: '0.0.0.0',
    port: 4173,
    allowedHosts: true,
    proxy: daemonProxy
  },
  build: {
    outDir: 'dist',
    sourcemap: false,
    chunkSizeWarningLimit: 600,
    rollupOptions: {
      output: {
        // Split the framework vendor code into its own long-lived chunk so
        // app updates don't bust the React cache (and vice versa).
        manualChunks(id) {
          if (id.includes('node_modules/react') || id.includes('node_modules/scheduler')) {
            return 'vendor-react';
          }
          if (id.includes('node_modules/lucide-react')) {
            return 'vendor-icons';
          }
          return undefined;
        }
      }
    }
  }
});
