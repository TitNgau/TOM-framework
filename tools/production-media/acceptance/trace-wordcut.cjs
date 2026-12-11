// Record commands issued by the installed native services. The bundle stays read-only.
const { readFileSync, appendFileSync, statSync } = require('node:fs');
const { spawn } = require('node:child_process');
const childProcess = require('node:child_process');
const { syncBuiltinESMExports } = require('node:module');
const { performance } = require('node:perf_hooks');

function record(value) {
  appendFileSync(process.env.TOM_WORDCUT_TRACE, JSON.stringify(value) + '\n');
}

childProcess.spawn = function (binary, argv, options) {
  const start = performance.now();
  const graphFlag = argv?.indexOf('-filter_complex_script');
  let filter = null;
  if (graphFlag >= 0) {
    const path = argv[graphFlag + 1];
    if (statSync(path).size <= 1024 * 1024) filter = readFileSync(path, 'utf8');
  }
  const child = spawn.call(this, binary, argv, options);
  record({ event: 'spawn', pid: child.pid, binary, argv, filter });
  child.once('close', (exit, signal) => record({
    event: 'close', pid: child.pid, exit, signal, seconds: (performance.now() - start) / 1000,
  }));
  return child;
};
syncBuiltinESMExports();
