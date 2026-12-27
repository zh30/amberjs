const semver = require('semver');
console.log(String(semver.satisfies('1.2.3', '^1.0.0')));