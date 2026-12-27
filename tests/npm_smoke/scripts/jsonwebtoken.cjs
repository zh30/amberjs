const jwt = require('jsonwebtoken');
const token = jwt.sign({ sub: 'amber' }, 'secret', { algorithm: 'HS256' });
const decoded = jwt.verify(token, 'secret');
console.log(decoded.sub);