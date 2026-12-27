const { z } = require('zod');
console.log(String(z.object({ n: z.number() }).parse({ n: 3 }).n === 3));