// What VirusTotal knows about files of other projects and ours, by their checksum.
// Nothing is uploaded.
import fs from 'node:fs';
import { ask, found } from './vt.mjs';
const all = {};
const day = (s) => (s ? new Date(s * 1000).toISOString().slice(0, 16) : '-');
for (const line of fs.readFileSync(process.argv[2], 'utf8').trim().split(/\r?\n/)) {
  const [name, sha] = line.split('\t');
  const { status, json } = await ask(`/files/${sha}`);
  const a = json?.data?.attributes;
  if (!a) { console.log(`${name} | unknown (${status})`); continue; }
  const dlls = (a.pe_info?.import_list ?? []).map((d) => d.library_name.toLowerCase());
  const crt = dlls.some((d) => d.startsWith('vcruntime')) ? 'dynamic' : dlls.some((d) => d.startsWith('api-ms-win-crt')) ? 'ucrt' : 'static';
  const ms = a.last_analysis_results?.Microsoft;
  const f = found(a.last_analysis_results);
  console.log([name, a.size, `first ${day(a.first_submission_date)}`, `last ${day(a.last_analysis_date)}`, `sent ${a.times_submitted}`, a.signature_info?.verified ?? 'unsigned', `crt ${crt}`, `Microsoft: ${ms ? ms.result ?? ms.category : 'missing'}`, `${f.length} found${f.length ? ' ' + f.join('; ') : ''}`, (a.tags ?? []).join(',')].join(' | '));
  all[name] = a;
  if (name.startsWith('ours')) {
    const b = await ask(`/files/${sha}/behaviour_summary`);
    all[name].behaviour = b.json?.data;
    if (a.sandbox_verdicts) console.log('   sandboxes:', JSON.stringify(a.sandbox_verdicts));
  }
}
fs.writeFileSync('look.json', JSON.stringify(all));
