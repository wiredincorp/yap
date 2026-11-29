import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [tailwindcss(), react()],
  build: { target: 'es2022', cssMinify: true },
  // Let the dev/preview server answer on the Tailscale hostname (tailscale serve proxies to localhost).
  // Listen on IPv4 loopback: Vite's default on Windows is IPv6-only, which `tailscale serve` can't reach.
  server: { host: '127.0.0.1', allowedHosts: ['.ts.net'] },
  preview: { host: '127.0.0.1', allowedHosts: ['.ts.net'] },
});
