// Installs the packed SDK, with its dependencies from the npm registry, into an empty project
// as a user would, and checks the native addons that come with it. The workspace links its
// own packages, so the other tests do not see the published versions the SDK depends on.
const assert = require('node:assert/strict')

const { execFileSync } = require('node:child_process')

const { sign } = require('node:crypto')

const fs = require('node:fs')

const os = require('node:os')

const path = require('node:path')

const { after, before, test } = require('node:test')

const {
  privateKey,
  key,
  u32,
  u64,
  signedV1Transfer,
} = require('../../solana-entry-decoder/test/fixtures/wire.cjs')

const MACH_O_64 = 0xfeedfacf
const LC_SYMTAB = 0x2

/** The file offset of a Mach-O string table, or null when `file` is not a 64-bit Mach-O. */
const stringTableOffset = (file) => {
  const data = fs.readFileSync(file)
  if (data.readUInt32LE(0) !== MACH_O_64) return null
  let command = 32
  for (let left = data.readUInt32LE(16); left > 0; left -= 1) {
    if (data.readUInt32LE(command) === LC_SYMTAB) {
      return data.readUInt32LE(command + 16)
    }
    command += data.readUInt32LE(command + 4)
  }

  return null
}

const project = fs.mkdtempSync(path.join(os.tmpdir(), 'packed-sdk-'))

const run = (command, args, options) =>
  execFileSync(command, args, { cwd: project, encoding: 'utf8', ...options })
/** Runs an ES module in the project and parses what it prints. */
const runModule = (code, input, timeout = 20_000) =>
  JSON.parse(
    run('node', ['--input-type=module', '-e', code], { input, timeout }),
  )

before(() => {
  run('pnpm', ['pack', '--pack-destination', project], {
    cwd: path.join(__dirname, '..'),
  })

  const [tarball] = fs.readdirSync(project)
  fs.writeFileSync(
    path.join(project, 'package.json'),
    JSON.stringify({ private: true, type: 'module' }),
  )
  run('npm', ['install', '--no-audit', '--no-fund', `./${tarball}`])
})
after(() => fs.rmSync(project, { recursive: true, force: true }))

test('GeyserClient has its types with module nodenext and with a bundler', () => {
  fs.writeFileSync(
    path.join(project, 'types.ts'),
    `import { GeyserClient } from '@validators-dao/solana-stream-sdk'
     const stream = await new GeyserClient('http://localhost').subscribe()
     stream.on('data', (update) => { const slot: string | undefined = update.slot?.slot; void slot })`,
  )
  // A project can have this line to get past the error of 4.1.0. The types are any then.
  fs.writeFileSync(
    path.join(project, 'workaround.d.ts'),
    `declare module '@triton-one/yellowstone-grpc'`,
  )
  fs.writeFileSync(
    path.join(project, 'worked-around.ts'),
    `/// <reference path="./workaround.d.ts" />
     import { GeyserClient } from '@validators-dao/solana-stream-sdk'
     const stream = await new GeyserClient('http://localhost').subscribe()
     stream.on('data', (update: any) => void update.slot)`,
  )

  const typeRoots = path.resolve(
    require.resolve('@types/node/package.json'),
    '../..',
  )
  for (const file of ['types.ts', 'worked-around.ts']) {
    for (const mode of [
      ['nodenext'],
      ['esnext', '--moduleResolution', 'bundler'],
    ]) {
      run(process.execPath, [
        require.resolve('typescript/lib/tsc.js'),
        ...['--noEmit', '--strict', '--skipLibCheck', '--target', 'es2024'],
        ...['--typeRoots', typeRoots, '--types', 'node'],
        ...['--module', ...mode, file],
      ])
    }
  }
})
