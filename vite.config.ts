import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  test: { css: { include: [/\.css(?:\?|$)/] } },
  server: {
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ["**/target/**", "**/build/**", "**/src-tauri/**", "**/.git/**"],
    },
  },
  build: {
    target: "es2022",
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (
            id.includes("node_modules") &&
            /[/\\](react|react-dom|scheduler)[/\\]/.test(id)
          )
            return "react-core";
          if (
            id.includes("node_modules") &&
            /[/\\](recharts|d3-[^/\\]+|@reduxjs|react-redux|immer|reselect)[/\\]/.test(
              id,
            )
          )
            return "charts";
        },
      },
    },
  },
});
