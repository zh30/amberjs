const esbuild = require('esbuild');
const out = esbuild.transformSync('let answer = 6', { loader: 'js' });
console.log(out.code.includes('answer'));