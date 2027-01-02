// Копии аддонов, идущих внутри программы. Сборка читает только bundled/.
// Voice копируется отдельно (sync-voice.mjs): его аддон лежит в vendor/voice.
//   node tools/sync-bundled.mjs                 обновить из соседних репозиториев
//   node tools/sync-bundled.mjs --check         копии совпадают с manifest.json
//   node tools/sync-bundled.mjs --check-source  и с соседними репозиториями
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';

// Новый встроенный аддон — запись здесь и в app/build_bundled.rs.
const PACKAGES = { 'advanced-login': 'kikita-wow-advanced-login' };

const manager = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const bundled = path.join(manager, 'bundled');
const manifestPath = path.join(bundled, 'manifest.json');
const hash = data => createHash('sha256').update(data).digest('hex');

function walk(root, relative = '') {
  const result = [];
  for (const entry of fs.readdirSync(path.join(root, relative), { withFileTypes: true })) {
    const name = relative ? `${relative}/${entry.name}` : entry.name;
    if (entry.isSymbolicLink()) throw Error(`Ссылка запрещена: ${name}`);
    if (entry.isDirectory()) result.push(...walk(root, name));
    else if (entry.isFile()) result.push(name);
  }
  return result.sort();
}
// Git может менять окончания строк при checkout. Бинарные файлы сохраняем побайтно.
function sourceRead(file) {
  const data = fs.readFileSync(file);
  const text = /\.(lua|toc|xml|txt|json|md)$/i.test(file) || path.basename(file) === 'LICENSE';
  return text ? Buffer.from(data.toString('utf8').replace(/\r\n/g, '\n')) : data;
}
function expected(repo) {
  const source = path.resolve(manager, '..', repo);
  const names = [...walk(source, 'addon'), 'LICENSE'];
  return new Map(names.map(name => [name, sourceRead(path.join(source, name))]));
}
const sums = files => Object.fromEntries(
  [...files].sort(([a], [b]) => a.localeCompare(b, 'en')).map(([name, data]) => [name, hash(data)]));
const same = (a, b) => JSON.stringify(Object.entries(a).sort()) === JSON.stringify(Object.entries(b).sort());

function verify() {
  const manifest = JSON.parse(fs.readFileSync(manifestPath));
  const actual = walk(bundled).filter(n => n !== 'manifest.json');
  const listed = Object.entries(manifest.packages)
    .flatMap(([id, p]) => Object.keys(p.files).map(name => `${id}/${name}`)).sort();
  if (JSON.stringify(actual) !== JSON.stringify(listed)) throw Error('Состав bundled/ не совпадает с manifest.json');
  for (const [id, p] of Object.entries(manifest.packages))
    for (const [name, sum] of Object.entries(p.files))
      if (hash(fs.readFileSync(path.join(bundled, id, name))) !== sum) throw Error(`SHA-256: ${id}/${name}`);
  if (!same(Object.keys(PACKAGES), Object.keys(manifest.packages))) throw Error('Изменился список встроенных аддонов');
  return manifest;
}

if (process.argv.includes('--check') || process.argv.includes('--check-source')) {
  const manifest = verify();
  if (process.argv.includes('--check-source'))
    for (const [id, repo] of Object.entries(PACKAGES))
      if (!same(sums(expected(repo)), manifest.packages[id].files)) throw Error(`Изменён исходник: ${repo}`);
  console.log('Встроенные аддоны проверены');
} else {
  // Сначала прочитать всё: без соседнего репозитория прежние копии остаются.
  const packages = {};
  const output = Object.entries(PACKAGES).map(([id, repo]) => {
    const files = expected(repo);
    const revision = execFileSync('git', ['-C', path.resolve(manager, '..', repo), 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
    packages[id] = { source: `kikita-wow/${repo}`, baseRevision: revision, files: sums(files) };
    return [id, files];
  });
  for (const [id, files] of output) {
    fs.rmSync(path.join(bundled, id), { recursive: true, force: true });
    for (const [name, data] of files) {
      const target = path.join(bundled, id, name);
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.writeFileSync(target, data);
    }
  }
  fs.writeFileSync(manifestPath, JSON.stringify({ format: 1, packages }, null, 2) + '\n');
  verify();
  console.log(`Синхронизировано встроенных аддонов: ${output.length}`);
}
