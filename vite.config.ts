import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { astryxStylex } from "@astryxdesign/build/vite";
// @ts-expect-error type error without @types/node package
import process from "node:process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const host = process.env.TAURI_DEV_HOST;
const rootDir = path.dirname(fileURLToPath(import.meta.url));

// https://vite.dev/config/
export default defineConfig(() => ({
  plugins: [
    // Astryx 공식 Vite 예제 방식: StyleX 컴파일과 commonJS 모듈 해석을 적용함
    ...astryxStylex({
      stylexOptions: {
        dev: process.env.NODE_ENV === "development",
        runtimeInjection: false,
        propertyValidationMode: "throw",
        treeshakeCompensation: true,
        unstable_moduleResolution: {
          type: "commonJS",
          rootDir,
        },
      },
    }),
    react(),
  ],
  resolve: {
    alias: {
      "@astryxdesign/core": path.resolve(
        rootDir,
        "node_modules/@astryxdesign/core/src",
      ),
    },
  },
  optimizeDeps: {
    exclude: ["@astryxdesign/core", "@astryxdesign/theme-neutral"],
  },

  // Vite options tailored for Tauri development and only applied in tauri dev / tauri build
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching src-tauri
      ignored: ["**/src-tauri/**"],
    },
  },
}));
