// Has VirusTotal look at every program in a folder, and again a while later:
// some scanners only answer then.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { ask, found, sleep } from './vt.mjs';
const WAIT = Number(process.env.WAIT_MIN ?? 18) * 60000, ROUNDS = Number(process.env.ROUNDS ?? 2);
const files = fs.readdirSync(process.argv[2], { recursive: true }).filter((f) => f.endsWith('.exe')).sort().map((f) => {
  const full = path.join(process.argv[2], f), bytes = fs.readFileSync(full);
  return { name: f.replaceAll('\\', '/'), full, bytes, sha: crypto.createHash('sha256').update(bytes).digest('hex'), says: [] };
});
const verdict = async (id) => {
  for (let n = 0; n < 25; n++) {
    const { json } = await ask(`/analyses/${id}`);
    const a = json?.data?.attributes;
    if (a?.status === 'completed') return { ms: a.results?.Microsoft ? a.results.Microsoft.result ?? a.results.Microsoft.category : 'missing', all: found(a.results) };
  }
  return { ms: 'no answer', all: [] };
};
for (const f of files) {
  const form = new FormData();
  form.append('file', new Blob([f.bytes]), path.basename(f.full));
  let to = '/files';
  if (f.bytes.length > 32e6) to = (await ask('/files/upload_url')).json.data;
  const { status, json } = await ask(to, { method: 'POST', body: form });
  f.id = json?.data?.id; f.sent = Date.now();
  console.log(`sent ${f.name} ${f.bytes.length} ${f.sha} (${status})`);
}
for (let round = 1; round <= ROUNDS; round++) {
  if (round > 1) {
    for (const f of files) {
      await sleep(Math.max(0, f.sent + (round - 1) * WAIT - Date.now()));
      f.id = (await ask(`/files/${f.sha}/analyse`, { method: 'POST' })).json?.data?.id;
    }
  }
  for (const f of files) {
    const v = await verdict(f.id); f.says.push(v);
    console.log(`round ${round} | ${f.name} | Microsoft: ${v.ms} | ${v.all.length} found${v.all.length ? ' ' + v.all.join('; ') : ''}`);
  }
}
console.log('\n=== all');
for (const f of files) console.log(`${f.name} | ${f.says.map((s) => s.ms).join(' -> ')} | ${f.says.at(-1).all.join('; ')} | ${f.sha}`);
fs.writeFileSync('scan.json', JSON.stringify(files.map(({ bytes, ...rest }) => rest)));
