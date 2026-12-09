// Preview Node `https` client smoke (see docs/HTTPS_CLIENT_CONTRACT.md).
// Against a public endpoint with webpki roots (rejectUnauthorized default true).
const https = require('https');

const req = https.get('https://example.com/', (res) => {
  let body = '';
  res.on('data', (c) => {
    body += c;
  });
  res.on('end', () => {
    console.log('status', res.statusCode);
    console.log('bytes', body.length);
    console.log('HTTPS_PREVIEW_OK');
  });
});
req.on('error', (e) => {
  console.error('HTTPS_PREVIEW_ERR', e.message || e);
  process.exitCode = 1;
});
