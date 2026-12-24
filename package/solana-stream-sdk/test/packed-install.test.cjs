// Installs the packed SDK, with its dependencies from the npm registry, into an empty project
// as a user would, and checks the native addons that come with it. The workspace links its
// own packages, so the other tests do not see the published versions the SDK depends on.
const assert = require('node:assert/strict')
const { execFileSync } = require('node:child_process')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { test } = require('node:test')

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

test('the packed SDK loads in an empty project, and its macOS addons load on macOS 27', () => {
  const project = fs.mkdtempSync(path.join(os.tmpdir(), 'packed-sdk-'))
  const run = (command, args, cwd = project) =>
    execFileSync(command, args, { cwd, encoding: 'utf8' })
  try {
    run(
      'pnpm',
      ['pack', '--pack-destination', project],
      path.join(__dirname, '..'),
    )
    const [tarball] = fs.readdirSync(project)
    fs.writeFileSync(
      path.join(project, 'package.json'),
      JSON.stringify({ private: true, type: 'module' }),
    )
    run('npm', ['install', '--no-audit', '--no-fund', `./${tarball}`])

    // macOS 27 refuses a library whose string table is not 8-byte aligned ("mis-aligned
    // LINKEDIT string pool"). The packages carry every platform's addon, so any host sees it.
    const scope = path.join(project, 'node_modules/@validators-dao')
    const addons = fs
      .readdirSync(scope, { recursive: true })
      .filter((file) => /darwin.*\.node$/.test(file))
    assert.ok(addons.length >= 4, `macOS addons found: ${addons.join(', ')}`)
    for (const addon of addons) {
      const offset = stringTableOffset(path.join(scope, addon))
      assert.equal(offset % 8, 0, `macOS 27 cannot load ${addon}`)
    }

    const script = `
      import { GeyserClient, ShredsClient, decodeSolanaEntries } from '@validators-dao/solana-stream-sdk'
      console.log(typeof GeyserClient, typeof ShredsClient, decodeSolanaEntries(Buffer.alloc(8)).length)
    `
    assert.equal(
      run('node', ['--input-type=module', '-e', script]).trim(),
      'function function 0',
    )
  } finally {
    fs.rmSync(project, { recursive: true, force: true })
  }
})
