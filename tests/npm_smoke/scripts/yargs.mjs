import yargs from 'yargs/yargs';
import { hideBin } from 'yargs/helpers';
const argv = yargs(hideBin(['node', 'script', 'run', '--fast', 'x'])).argv;
console.log(`${argv._.join(',')}:${argv.fast}`);