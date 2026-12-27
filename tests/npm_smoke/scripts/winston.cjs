const winston = require('winston');
const log = winston.createLogger({ transports: [new winston.transports.Console({ silent: true })] });
console.log(typeof log.info);