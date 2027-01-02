// VirusTotal, four questions a minute as a free key may ask.
const KEY = process.env.VT_API_KEY;
const API = 'https://www.virustotal.com/api/v3';
let last = 0;
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export async function ask(path, init = {}) {
  for (let n = 0; n < 30; n++) {
    await sleep(Math.max(0, last + 15500 - Date.now()));
    last = Date.now();
    const r = await fetch(path.startsWith('http') ? path : API + path, { ...init, headers: { 'x-apikey': KEY, ...(init.headers ?? {}) } }).catch((e) => ({ status: 0, text: async () => String(e) }));
    if (r.status === 429 || r.status === 0 || r.status >= 500) { await sleep(30000); continue; }
    return { status: r.status, json: await r.json().catch(() => null) };
  }
  return { status: -1, json: null };
}
export const found = (results) => Object.entries(results ?? {}).filter(([, v]) => ['malicious', 'suspicious'].includes(v.category)).map(([k, v]) => `${k}: ${v.result}`);
