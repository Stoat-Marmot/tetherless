import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  // The window refuses files written inside the page, so keep every one separate.
  build: { target: "esnext", assetsInlineLimit: 0, modulePreload: { polyfill: false } },
});
