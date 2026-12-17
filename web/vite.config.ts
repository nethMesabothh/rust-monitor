/// <reference types="vitest/config" />
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// `npm run build` writes the finished page straight into the Rust project (src/web),
// where the server embeds it with include_str!. Fixed file names, no hashes: the Rust
// side asks for exactly /app.js and /app.css.
export default defineConfig({
  plugins: [react()],
  build: {
    outDir: "../src/web",
    emptyOutDir: true,
    cssCodeSplit: false,
    rollupOptions: {
      output: {
        entryFileNames: "app.js",
        chunkFileNames: "app.js",
        assetFileNames: "app.[ext]",
      },
    },
  },
  server: {
    // `npm run dev`: the page is served by Vite, the data comes from the Rust server.
    // Start it with:  cargo run --bin rust-monitor-server -- --local   (port 8080)
    proxy: { "/api": "http://127.0.0.1:8080" },
  },
  test: {
    environment: "jsdom",
    include: ["tests/**/*.test.{ts,tsx}"],
  },
});
