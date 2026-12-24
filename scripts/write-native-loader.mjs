// Writes dist/index.js of a native package. Run it in the package after `napi build --no-js`.
//
// napi can generate a loader. That one also looks for packages these packages do not have and
// for a path in the environment, and it reports a missing binary without an error code. Every
// supported binary is in dist/, so choosing one takes a few lines.
import { readFileSync, writeFileSync } from 'node:fs'

const { name } = JSON.parse(readFileSync('package.json', 'utf8'))
const types = readFileSync('dist/index.d.ts', 'utf8')
const declared = types.match(/^export declare .*/gm) ?? []
if (declared.length === 0) throw new Error('dist/index.d.ts declares nothing')
const names = declared.map((line) => {
  const name =
    /^export declare (?:class|const enum|function) (\w+)\b(?!\$)/.exec(
      line,
    )?.[1]
  if (!name) throw new Error(`Teach this script to export: ${line}`)
  return name
})

writeFileSync(
  'dist/index.js',
  `// Written by scripts/write-native-loader.mjs.
const { arch, platform, report } = process

// Bundlers treat a require in a try block as one that may fail. Without it, rollup moves all
// four to the top of the file, and esbuild stops when a binary was deleted.
const binaries = {
${[
  ['darwin-arm64', 'darwin-arm64'],
  ['darwin-x64', 'darwin-x64'],
  ['linux-arm64', 'linux-arm64-gnu'],
  ['linux-x64', 'linux-x64-gnu'],
]
  .map(
    ([system, file]) => `  '${system}': () => {
    try {
      return require('./index.${file}.node')
    } catch (error) {
      throw error
    }
  },`,
  )
  .join('\n')}
}

const load = () => {
  const musl =
    platform === 'linux' &&
    typeof report?.getReport === 'function' &&
    !report.getReport().header.glibcVersionRuntime
  const binary = binaries[platform + '-' + arch]
  if (binary && !musl) return binary()
  const error = new Error(
    '${name} has no binary for ' + platform + '-' + arch + (musl ? ' with musl' : '') +
      '. It runs on Linux with glibc and on macOS, x64 and ARM64.',
  )
  error.code = 'MODULE_NOT_FOUND'
  throw error
}

const native = load()
${names.map((exported) => `module.exports.${exported} = native.${exported}`).join('\n')}
`,
)
