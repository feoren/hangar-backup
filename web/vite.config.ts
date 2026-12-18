import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react()],
  server: {
    port: 1430,
    strictPort: true,
    // The server from `cargo run -p hangar-backup-server`, with its own certificate;
    // HANGAR_BACKUP_DEV_API names another one, such as a test server on another port.
    proxy: {
      "/api": {
        target: process.env.HANGAR_BACKUP_DEV_API ?? "https://127.0.0.1:8080",
        secure: false,
      },
    },
  },
  // The server's content security policy allows no inlined data: addresses.
  build: { target: "es2022", assetsInlineLimit: 0 },
  test: { environment: "happy-dom" },
});
