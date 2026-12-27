const Ajv = require('ajv');
const ajv = new Ajv();
const validate = ajv.compile({ type: 'number' });
console.log(String(validate(7) && validate.errors === null));