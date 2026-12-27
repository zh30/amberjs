const { marked } = require('marked');
console.log(marked.parse('# Hi').trim());