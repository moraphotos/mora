import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  // MapLibre's worker is an ES module (it imports maplibre-gl-shared).
  worker: { format: "es" },
  server: {
    port: 5173,
    proxy: {
      "/api": "http://127.0.0.1:8080",
      "/maps": "http://127.0.0.1:8080",
    },
  },
});
