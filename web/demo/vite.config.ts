import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// The interface with an invented server inside, for a website: static files that work in any
// folder and ask no network for anything.
export default defineConfig({
  root: import.meta.dirname,
  base: "./",
  publicDir: "../public",
  plugins: [react()],
  build: { target: "es2022", assetsInlineLimit: 0, outDir: "../dist-demo", emptyOutDir: true },
});
