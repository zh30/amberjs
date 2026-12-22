import assert from 'node:assert';
import fs from 'node:fs';
import { createRequire } from 'node:module';

const packageDir = new URL(
  '../../../benchmarks/idle_memory/node_modules/yargs/',
  import.meta.url,
);
if (!fs.existsSync(packageDir.pathname)) {
  console.log('CONFORMANCE_SKIP');
  process.exit(0);
}

const { default: yargs } = await import(new URL('index.mjs', packageDir).href);
const { hideBin } = await import(new URL('helpers/helpers.mjs', packageDir).href);

function build(argv) {
  return yargs(argv)
    .scriptName('demo')
    .locale('en')
    .exitProcess(false)
    .option('port', { alias: 'p', type: 'number', describe: 'port to bind', demandOption: true })
    .command('serve <dir>', 'start the server')
    .strict();
}

const argv = await build(hideBin(['amber', 'demo', 'serve', 'public', '-p', '8080'])).parseAsync();
assert.strictEqual(argv._.join(','), 'serve');
assert.strictEqual(argv.dir, 'public');
assert.strictEqual(argv.port, 8080);
assert.strictEqual(argv.p, 8080);

const help = await build([]).getHelp();
assert.ok(help.includes('demo serve <dir>  start the server'), help);
assert.ok(help.includes('port to bind'), help);
assert.ok(help.includes('[number] [required]'), help);

let message = '';
build(['serve', 'public']).parse([], {}, (error) => {
  message = error ? error.message : '';
});
assert.strictEqual(message, 'Missing required argument: port');

// yargs 18 is ESM-only and hands `require` its factory as "module.exports".
const required = createRequire(new URL('package.json', packageDir))('./index.mjs');
assert.strictEqual(required(['--port', '1']).parse().port, 1);

console.log('CONFORMANCE_PASS');
