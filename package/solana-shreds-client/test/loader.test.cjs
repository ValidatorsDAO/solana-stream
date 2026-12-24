const assert = require('node:assert/strict')
const { execFileSync } = require('node:child_process')
const { resolve } = require('node:path')
const { test } = require('node:test')

const binding = resolve(
  process.env.SHREDS_CLIENT_BINDING ?? `${__dirname}/../dist`,
)

/** The code and message of the error that loading the package throws after `setup` ran. */
const loadError = (setup) =>
  JSON.parse(
    execFileSync(
      'node',
      [
        '-e',
        `${setup}; try { require(process.argv[1]); console.log('{}') }
         catch ({ code, message }) { console.log(JSON.stringify({ code, message })) }`,
        binding,
      ],
      { encoding: 'utf8' },
    ),
  )

test('a system without a binary gets MODULE_NOT_FOUND, so an application can go on without the package', () => {
  const windows = loadError(
    `Object.defineProperty(process, 'platform', { value: 'win32' })`,
  )
  const alpine = loadError(`
    Object.defineProperty(process, 'platform', { value: 'linux' })
    process.report.getReport = () => ({ header: {} })`)
  assert.equal(windows.code, 'MODULE_NOT_FOUND')
  assert.match(windows.message, /no binary for win32-/)
  assert.equal(alpine.code, 'MODULE_NOT_FOUND')
  assert.match(alpine.message, /with musl/)
})
