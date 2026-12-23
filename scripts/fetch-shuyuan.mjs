// Fetch a random sample of book sources from https://shuyuan.yiove.com into corpus/shuyuan.
// Usage: node scripts/fetch-shuyuan.mjs [target=120] [pageSize=50]
import { mkdir, readdir, unlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { randomInt } from 'node:crypto';

const API = 'https://shuyuan-api.yiove.com';
const target = Number(process.argv[2] ?? 120);
const pageSize = Number(process.argv[3] ?? 50);
const outDir = join(process.cwd(), 'corpus', 'shuyuan');
await mkdir(outDir, { recursive: true });

async function getJson(url) {
  for (let attempt = 1; attempt <= 3; attempt++) {
    try {
      const res = await fetch(url, { headers: { 'User-Agent': 'rule-rt-corpus/0.1' } });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      return await res.json();
    } catch (err) {
      if (attempt === 3) throw err;
      await new Promise((r) => setTimeout(r, 500 * attempt));
    }
  }
}

// Remove the previous sample so the directory always represents one batch.
for (const name of await readdir(outDir)) {
  if (name.endsWith('.json')) await unlink(join(outDir, name));
}

const probe = await getJson(`${API}/shuyuan/book-sources?page=1&page_size=1`);
const total = Number(probe.total ?? 0);
if (!Number.isFinite(total) || total <= 0) {
  throw new Error(`invalid total from API: ${probe.total}`);
}
const sampleSize = Math.min(target, total);
const selectedIndices = new Set();
while (selectedIndices.size < sampleSize) {
  selectedIndices.add(randomInt(0, total));
}

// Map each uniformly sampled global index to (page, offset) instead of
// choosing random pages first. The old approach clustered samples within a
// page and under-represented every other page.
const positionsByPage = new Map();
for (const index of [...selectedIndices].sort((a, b) => a - b)) {
  const page = Math.floor(index / pageSize) + 1;
  const offset = index % pageSize;
  if (!positionsByPage.has(page)) positionsByPage.set(page, []);
  positionsByPage.get(page).push({ index, offset });
}
const pages = [...positionsByPage.keys()].sort((a, b) => a - b);
console.error(
  `sampling ${sampleSize} uniformly from total ${total} across ${pages.length} random pages: ${pages.join(', ')}`,
);

const byId = new Map();
for (const page of pages) {
  try {
    const data = await getJson(`${API}/shuyuan/book-sources?page=${page}&page_size=${pageSize}`);
    const items = data.items ?? [];
    for (const { index, offset } of positionsByPage.get(page)) {
      const item = items[offset];
      if (item) byId.set(item.id, item);
      else console.error(`skip index ${index}: page ${page} offset ${offset} missing`);
    }
    console.error(`page ${page}: ${items.length} items (selected ${byId.size})`);
  } catch (err) {
    console.error(`skip page ${page}: ${err.message}`);
  }
}

const candidates = [...byId.values()];
for (let i = candidates.length - 1; i > 0; i--) {
  const j = randomInt(0, i + 1);
  [candidates[i], candidates[j]] = [candidates[j], candidates[i]];
}

const index = [];
let cursor = 0;
const workers = Array.from({ length: 12 }, async () => {
  while (index.length < target && cursor < candidates.length) {
    const item = candidates[cursor++];
    try {
      const detail = await getJson(`${API}/shuyuan/book-source/${item.id}`);
      const raw = detail.origin_json ?? detail.json ?? detail.source_json;
      if (typeof raw !== 'string') throw new Error('no origin_json');
      const parsed = JSON.parse(raw);
      const sources = Array.isArray(parsed) ? parsed : [parsed];
      if (index.length >= target) return;
      const fileName = `${item.id}.json`;
      await writeFile(join(outDir, fileName), JSON.stringify(sources.length === 1 ? sources[0] : sources, null, 2) + '\n');
      index.push({
        id: item.id,
        name: item.name,
        url: item.url,
        description: item.description,
        is_valid: item.is_valid,
        create_time: item.create_time,
        view_total: item.view_total,
        count: sources.length,
        file: fileName,
        names: sources.map((s) => s.bookSourceName),
      });
      if (index.length % 20 === 0) console.error(`fetched ${index.length}/${target}`);
    } catch (err) {
      console.error(`skip ${item.id} ${item.name}: ${err.message}`);
    }
  }
});
await Promise.all(workers);
index.sort((a, b) => (b.create_time ?? 0) - (a.create_time ?? 0));
await writeFile(
  join(outDir, 'index.json'),
  JSON.stringify(
    {
      fetchedAt: new Date().toISOString(),
      mode: 'random-global-index',
      target,
      pageSize,
      total,
      indices: [...selectedIndices].sort((a, b) => a - b),
      pages,
      candidateCount: candidates.length,
      count: index.length,
      items: index,
    },
    null,
    2,
  ) + '\n',
);
console.error(`saved ${index.length} source records to ${outDir}`);
