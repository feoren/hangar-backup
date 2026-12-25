import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react()],
  server: {
    port: 1430,
    strictPort: true,
    // Tests compare with files outside: `api.test.ts` the codes of errors with those of the server,
    // `changelog.test.ts` the version with the one of the workspace, `reason.test.tsx` the reasons
    // with those of the protocol, `stick.test.tsx` what is done and told, `image-files.test.tsx`
    // what comes out of an image. An import marks a file outside as readable, but not when the test
    // itself comes from the cache of Vitest 5.1: after each change of such a file its test then
    // failed with "Denied ID" until the cache was gone. Vite asks for the path with and without its
    // "?raw", so each file is there twice; a whole folder would open more than needed.
    fs: {
      allow: [
        ".",
        ...[
          "../Cargo.toml",
          "../crates/hangar-backup-protocol/src/reason.rs",
          "../crates/hangar-backup-protocol/src/people.rs",
          "../crates/hangar-backup-protocol/src/watch.rs",
          "../crates/hangar-backup-protocol/src/disk.rs",
          "../server/src/http/admin/image_files.rs",
          "../server/src/http/error.rs",
        ].flatMap((file) => [file, `${file}?raw`]),
      ],
    },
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
