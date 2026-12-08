'use strict';

// End-to-end check of every Neon service the app uses. Runs the same
// Fonix/services/neon modules the Electron main process loads.
//
//   npm run neon:smoke

const path = require('path');

try { require('dotenv').config({ path: path.join(__dirname, '..', '.env'), quiet: true }); } catch { /* optional */ }

const neon = require('../Fonix/services/neon');

(async () => {
  console.log('[neon-smoke] services:', JSON.stringify(neon.status()));
  const results = await neon.selfTest({ log: console.log });
  const failed = Object.entries(results).filter(([, result]) => !result.ok);
  await neon.shutdown();
  console.log(`[neon-smoke] ${Object.keys(results).length - failed.length}/${Object.keys(results).length} services ok`);
  if (failed.length) {
    console.log('[neon-smoke] failed:', failed.map(([name]) => name).join(', '));
    process.exitCode = 1;
  }
})().catch(async (error) => {
  console.error('[neon-smoke] crashed:', (error && error.message) || error);
  try { await neon.shutdown(); } catch { /* ignore */ }
  process.exitCode = 1;
});
