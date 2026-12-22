import assert from 'node:assert';
import fs from 'node:fs';

const entry = new URL(
  '../../../benchmarks/idle_memory/node_modules/commander/index.js',
  import.meta.url,
);
if (!fs.existsSync(entry.pathname)) {
  console.log('CONFORMANCE_SKIP');
  process.exit(0);
}

const { Command, CommanderError } = await import(entry.href);

function build(output) {
  const program = new Command('demo')
    .version('1.2.3')
    .exitOverride()
    .configureOutput({
      writeOut: (text) => output.push(text),
      writeErr: (text) => output.push(text),
    });
  program
    .command('add')
    .description('add numbers')
    .argument('<n...>')
    .option('-s, --scale <k>', 'scale', Number, 1)
    .action(async (numbers, options) => {
      await null;
      output.push(numbers.map(Number).reduce((a, b) => a + b, 0) * options.scale);
    });
  return program;
}

const added = [];
await build(added).parseAsync(['add', '1', '2', '3', '--scale', '2'], { from: 'user' });
assert.strictEqual(added.join('|'), '12');

const help = [];
await assert.rejects(build(help).parseAsync(['--help'], { from: 'user' }));
assert.strictEqual(
  help.join(''),
  [
    'Usage: demo [options] [command]',
    '',
    'Options:',
    '  -V, --version         output the version number',
    '  -h, --help            display help for command',
    '',
    'Commands:',
    '  add [options] <n...>  add numbers',
    '  help [command]        display help for command',
    '',
  ].join('\n'),
);

const failed = [];
let error;
try {
  await build(failed).parseAsync(['add', '1', '--nope'], { from: 'user' });
} catch (caught) {
  error = caught;
}
assert.ok(error instanceof CommanderError);
assert.strictEqual(error.code, 'commander.unknownOption');
assert.strictEqual(failed.join(''), "error: unknown option '--nope'\n");

console.log('CONFORMANCE_PASS');
