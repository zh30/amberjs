const fs = require('fs');
const path = require('path');
const { globSync } = require('glob');
const dir = __dirname;
const fixture = path.join(dir, 'glob-fixture.txt');
fs.writeFileSync(fixture, 'ok');
const hits = globSync('glob-fixture.txt', { cwd: dir });
console.log(String(hits.length === 1 && hits[0].endsWith('glob-fixture.txt')));