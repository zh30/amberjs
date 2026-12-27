const bcrypt = require('bcryptjs');
const hash = bcrypt.hashSync('amber', 4);
console.log(String(hash.startsWith('$2')));