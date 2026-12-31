import { defineConfig } from 'tsup'

export default defineConfig({
  entry: ['src/index.ts', 'src/shreds.ts', 'src/geyser-client.ts'],
  format: ['esm'],
  dts: true,
  sourcemap: true,
  clean: true,
  splitting: false,
  shims: true,
  esbuildOptions(options) {
    options.platform = 'node'
    options.format = 'esm'
    options.loader = { '.js': 'jsx' }
  },
})
