import { defineConfig } from "vite";
import tailwindcss from "tailwindcss";

export default defineConfig({
  css: { postcss: { plugins: [tailwindcss({ content: ["./src/**/*.{ts,tsx}"] })] } },
  clearScreen: false,
  server: { host: "127.0.0.1", port: 1420, strictPort: true },
  build: { target: "chrome105" },
});
