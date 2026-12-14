run(async () => { addon.fatalException(new Error('fatal-exc')); await sleep(50); console.log('SHOULD_NOT_REACH'); });
