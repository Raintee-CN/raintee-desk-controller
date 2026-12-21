import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";

// Keep the standalone UI out of the Tauri bundle and vice versa.
export default defineConfig({
  plugins: [tailwindcss(), svelte()],
  publicDir: false,
  build: {
    target: "es2022",
    outDir: "dist-web",
    cssCodeSplit: false,
    rollupOptions: { input: "web.html", output: { inlineDynamicImports: true } },
  },
});
