const fse = require('fs-extra');
const path = require('path');
const target = path.join(__dirname, 'fs-extra-fixture.txt');
fse.outputFileSync(target, 'ok');
console.log(String(fse.pathExistsSync(target)));