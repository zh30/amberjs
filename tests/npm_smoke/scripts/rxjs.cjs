const { lastValueFrom } = require('rxjs');
const { toArray } = require('rxjs/operators');
const { of } = require('rxjs');
lastValueFrom(of(1, 2, 3).pipe(toArray())).then((arr) => {
  console.log(arr.join(','));
});