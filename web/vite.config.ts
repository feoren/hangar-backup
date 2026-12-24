import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react()],
  server: {
    port: 1430,
    strictPort: true,
    // `changelog.test.ts` compares the version with the one of the workspace, `reason.test.tsx` the
    // reasons with those of the protocol. An import marks a file outside as readable, but not when
    // the test itself comes from the cache of Vitest 5.1: after each change of such a file its test
    // then failed with "Denied ID" until the cache was gone.
    fs: { allow: [".", "../Cargo.toml", "../crates/hangar-backup-protocol/src/reason.rs"] },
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
