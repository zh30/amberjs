import got from 'got';
const res = await got('https://example.com', { timeout: { request: 15000 }, retry: { limit: 0 } });
console.log(String(res.statusCode === 200 && res.body.includes('Example Domain')));