run(async () => {
  addon.tsfnUnref(() => {});
  console.log('UNREF_DONE');
});
