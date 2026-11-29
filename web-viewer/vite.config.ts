import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath } from "node:url";

// The viewer does not use Monaco, but web-ui's index re-exports the Monaco
// editors of Terrarium. Without this, Vite processes Monaco and writes its
// workers and fonts into the bundle, although the viewer's code never loads
// them.
const external = ["monaco-editor"];

export default defineConfig({
  // A relative base, so the built viewer works at any mount: served at the
  // root by `iguana try` or under a subpath on the website, with no path
  // rewriting. App.svelte resolves BASE_URL against the document before use.
  base: "./",
  plugins: [
    svelte({
      compilerOptions: {
        // Shared components live outside web-viewer. Keep their scoped CSS
        // hashes independent of the checkout path so the bundle reproduces in CI.
        rootDir: fileURLToPath(new URL("../", import.meta.url)),
      },
    }),
  ],
  optimizeDeps: { exclude: external },
  build: {
    // The output lives inside the iguana crate so cargo packages it and a
    // registry build of iguana works without npm. It is committed there.
    outDir: "../iguana/viewer-dist",
    emptyOutDir: true,
    rollupOptions: {
      external,
      // Stable output names (no content hash). The output is committed and
      // embedded in the iguana binary, so a rebuild should rewrite the same
      // files rather than churn the git history with new hashed filenames
      // each time.
      output: {
        entryFileNames: "assets/[name].js",
        chunkFileNames: "assets/[name].js",
        assetFileNames: "assets/[name][extname]",
      },
    },
  },
  // The parse worker is an ES module, because it imports the wasm parser's
  // module at runtime. Its file has a stable name for the same reason as the
  // other output.
  worker: {
    format: "es",
    rollupOptions: { output: { entryFileNames: "assets/[name].js" } },
  },
  server: {
    port: 5174,
    strictPort: true,
  },
});
