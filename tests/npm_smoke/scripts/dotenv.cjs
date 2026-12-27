const dotenv = require('dotenv');
const r = dotenv.config({ path: require('path').join(__dirname, 'missing.env') });
console.log(String(r.error === undefined));