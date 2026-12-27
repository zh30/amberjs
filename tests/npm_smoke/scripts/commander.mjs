import { Command } from 'commander';
const program = new Command('demo').version('1.0.0');
console.log(program.version());