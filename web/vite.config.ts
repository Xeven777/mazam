import { resolve } from "node:path"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig } from "vite"

// https://vite.dev/config/
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": resolve(import.meta.dirname, "./src"),
    },
  },
  // Dev-only: proxy API + WebSocket to fp-server (no CORS needed).
  server: {
    proxy: {
      "/health": "http://127.0.0.1:3100",
      "/tracks": "http://127.0.0.1:3100",
      "/upload": "http://127.0.0.1:3100",
      "/audio": "http://127.0.0.1:3100",
      "/match": { target: "ws://127.0.0.1:3100", ws: true },
    },
  },
})
