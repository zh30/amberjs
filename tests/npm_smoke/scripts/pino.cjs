const pino = require('pino');
const logger = pino({ level: 'info' }, pino.destination({ sync: true }));
logger.info({ smoke: 'pino' }, 'hello');