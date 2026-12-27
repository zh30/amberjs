const cheerio = require('cheerio');
const $ = cheerio.load('<p>hi</p>');
console.log($('p').text());