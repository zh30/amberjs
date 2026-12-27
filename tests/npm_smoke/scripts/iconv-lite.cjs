const iconv = require('iconv-lite');
console.log(iconv.encode('α', 'utf8').toString('hex'));