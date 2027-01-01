const pino = require('pino');
const logger = pino(
  {
    level: 'info',
    timestamp: () => ',"time":0',
    base: { pid: 0, hostname: 'smoke' },
  },
  pino.destination({ sync: true }),
);
logger.info({ smoke: 'pino' }, 'hello');