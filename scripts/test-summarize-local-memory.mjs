import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

for (const invalid of ['none', 'worker-mode', 'null-row', 'wrong-total', 'missing-child', 'unknown-run', 'failed-idle', 'navigated-idle', 'worker-mode-unknown', 'worker-mode-no-watch', 'worker-mode-extra-read', 'worker-mode-shell', 'worker-mode-two-shells']) {
  test(`local memory publication ${invalid === 'none' ? 'redacts and reconciles' : invalid === 'worker-mode' ? 'accepts 4 read and 1 watch workers by workerMode' : invalid === 'worker-mode-shell' ? 'accepts 4 read, 1 watch and 1 shell worker by workerMode' : 'rejects ' + invalid}`, () => {
    const directory = mkdtempSync(join(tmpdir(), 'projectpane-summary-'));
    try {
      const run = join(directory, 'local-current-real');
      mkdirSync(run);
      const modes = {
        'worker-mode': ['read', 'read', 'read', 'read', 'watch'],
        'worker-mode-shell': ['read', 'read', 'read', 'read', 'watch', 'shell'],
        'worker-mode-two-shells': ['read', 'read', 'read', 'read', 'watch', 'shell', 'shell'],
        'worker-mode-unknown': ['read', 'read', 'read', 'unknown', 'watch'],
        'worker-mode-no-watch': ['read', 'read', 'read', 'read', 'read'],
        'worker-mode-extra-read': ['read', 'read', 'read', 'read', 'read', 'watch'],
      }[invalid];
      const names = ['projectpane', ...(modes ?? Array(4).fill(null)).map(() => 'projectpane-read-worker')];
      const processes = names.map((name, index) => ({ name, role: name, privateBytes: 100 + index, workingSetBytes: 200, handles: 1, id: 34567 + index, ...(modes && index > 0 ? { workerMode: modes[index - 1] } : {}) }));
      const total = key => processes.reduce((sum, p) => sum + p[key], 0);
      const sample = { utc: '2026-10-04T00:00:00Z', privateBytes: total('privateBytes'), workingSetBytes: total('workingSetBytes'), handles: total('handles'), missingProcesses: 0, discoveredProcesses: processes.length, processes };
      if (invalid === 'null-row') processes[0].privateBytes = null;
      if (invalid === 'wrong-total') sample.privateBytes++;
      if (invalid === 'missing-child') sample.missingProcesses++;
      const save = (file, data) => writeFileSync(join(run, file), JSON.stringify(data));
      save('run.json', { status: 'passed', blocks: 0, cyclesPerBlock: 10, appProcessId: 34567 });
      save('memory-ui-0.json', { status: 'passed', cycles: 0 });
      save('memory-idle-0.json', {
        status: invalid === 'failed-idle' ? 'failed' : 'passed',
        observationOnly: invalid !== 'navigated-idle',
        observationPoint: 'after process sampling; no navigation',
        ipcCallbacks: 0, rowDom: 48, jsHeap: { usedSize: 1024 }, dom: { nodes: 800 },
        privatePath: 'PRIVATE-PATH-MUST-NOT-BE-PUBLISHED',
      });
      save('memory-processes-0.json', { samples: Array.from({ length: 30 }, () => sample) });
      const output = join(directory, 'report.json');
      const args = [resolve('scripts/summarize-local-memory.mjs'), '--input', directory, '--output', output];
      if (invalid === 'unknown-run') args.push('--runs', 'local-final-real');
      const result = spawnSync(process.execPath, args, { encoding: 'utf8' });
      if (invalid === 'none' || invalid === 'worker-mode' || invalid === 'worker-mode-shell') {
        assert.equal(result.status, 0, result.stderr);
        const text = readFileSync(output, 'utf8');
        assert.ok(!text.includes('34567') && !text.includes('appProcessId') && !text.includes('PRIVATE-PATH'));
        const report = JSON.parse(text);
        assert.equal(report.runs[0].blocks[0].summary.privateBytes.median, sample.privateBytes);
        if (invalid === 'none') assert.equal(sample.privateBytes, 510);
        assert.ok(!text.includes('workerMode'));
        const shellHost = report.runs[0].blocks[0].shellHost;
        assert.equal(shellHost.present, invalid === 'worker-mode-shell');
        if (shellHost.present) assert.equal(shellHost.privateBytes.median, 106);
        else assert.equal(shellHost.privateBytes, null);
        assert.equal(report.runs[0].blocks[0].afterSampling.ipcCallbacks, 0);
        assert.equal(report.runs[0].blocks[0].afterSampling.jsHeap.usedSize, 1024);
      } else assert.notEqual(result.status, 0);
    } finally { rmSync(directory, { recursive: true }); }
  });
}
