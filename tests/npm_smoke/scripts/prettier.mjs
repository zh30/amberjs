const out = await import('prettier');
const formatted = await out.default.format("const x=1", { parser: 'babel' });
console.log(formatted.trim().includes('const x'));