const { v4, validate } = require('uuid');
const id = v4();
console.log(String(validate(id)));