// Writes dist/index.js of a native package. Run it in the package after `napi build --no-js`.
//
// napi can generate a loader. That one also looks for packages these packages do not have and
// for a path in the environment, and it reports a missing binary without an error code. Every
// supported binary is in dist/, so choosing one takes a few lines.
import { readFileSync, writeFileSync } from 'node:fs'

const { name } = JSON.parse(readFileSync('package.json', 'utf8'))
const types = readFileSync('dist/index.d.ts', 'utf8')
const names = [
  ...types.matchAll(/^export declare (?:class|const enum|function) (\w+)/gm),
].map(([, exported]) => exported)
if (names.length === 0) throw new Error('dist/index.d.ts declares nothing')

writeFileSync(
  'dist/index.js',
  `// Written by scripts/write-native-loader.mjs.
const { arch, platform, report } = process

const binaries = {
  'darwin-arm64': () => require('./index.darwin-arm64.node'),
  'darwin-x64': () => require('./index.darwin-x64.node'),
  'linux-arm64': () => require('./index.linux-arm64-gnu.node'),
  'linux-x64': () => require('./index.linux-x64-gnu.node'),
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
