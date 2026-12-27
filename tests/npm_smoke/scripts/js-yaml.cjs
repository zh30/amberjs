const yaml = require('js-yaml');
console.log(yaml.dump({ a: 1 }).trim().startsWith('a:'));