// Uploads every program in a folder and asks for the verdict that counts, that of a
// while later. As few questions as possible: there are 500 a day.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { ask, found, sleep } from './vt.mjs';
const minutes = (n) => n * 60000;
const quota = async (when) => {
  const { json } = await ask(`/users/${process.env.VT_API_KEY}/overall_quotas`);
  const day = json?.data?.api_requests_daily?.user ?? {};
  console.log(`${when}: ${day.used} of ${day.allowed} questions today`);
};
await quota('before');
const files = process.argv[2] ? fs.readdirSync(process.argv[2], { recursive: true }).filter((f) => f.endsWith('.exe')).sort() : [];
const all = [];
for (const name of files) {
  const bytes = fs.readFileSync(path.join(process.argv[2], name));
  const form = new FormData();
  form.append('file', new Blob([bytes]), path.basename(name));
  const { status } = await ask('/files', { method: 'POST', body: form });
  const sha = crypto.createHash('sha256').update(bytes).digest('hex');
  all.push({ name: name.replaceAll('\\', '/'), sha, sent: Date.now() });
  console.log(`sent ${name} ${bytes.length} ${sha} (${status})`);
}
for (const f of all) {
  await sleep(Math.max(0, f.sent + minutes(18) - Date.now()));
  f.id = (await ask(`/files/${f.sha}/analyse`, { method: 'POST' })).json?.data?.id;
}
if (all.length) await sleep(minutes(3));
for (const f of all) {
  let a;
  for (let n = 0; n < 8; n++) {
    a = (await ask(`/analyses/${f.id}`)).json?.data?.attributes;
    if (a?.status === 'completed') break;
    await sleep(minutes(1));
  }
  f.says = a?.results?.Microsoft ? a.results.Microsoft.result ?? a.results.Microsoft.category : a?.status ?? 'no answer';
  console.log(`VERDICT ${f.name} | ${f.says} | ${found(a?.results).join('; ')} | ${f.sha}`);
}
await quota('after');
