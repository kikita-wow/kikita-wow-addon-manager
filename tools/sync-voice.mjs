// Синхронизация исходников Voice. Сборка менеджера использует только vendor/voice.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';

const manager = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const vendor = path.join(manager, 'vendor', 'voice');
const source = path.resolve(manager, '..', 'kikita-wow-voice-input');
const manifestPath = path.join(vendor, 'manifest.json');
const hash = data => createHash('sha256').update(data).digest('hex');
const read = file => fs.readFileSync(file);
// Git может менять окончания строк при checkout. Бинарные файлы сохраняем побайтно.
function sourceRead(name) {
  const data = read(path.join(source, name));
  const text = /\.(rs|toml|lock|md|lua|toc|xml|txt|json|py|cjs|svg|rc|manifest|ya?ml)$/i.test(name) || path.basename(name) === 'LICENSE';
  return text ? Buffer.from(data.toString('utf8').replace(/\r\n/g, '\n')) : data;
}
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
function expected() {
  const files = new Map();
  for (const dir of ['src', 'addon', 'assets', 'tests']) {
    for (const name of walk(source, dir)) files.set(name, sourceRead(name));
  }
  for (const name of ['Cargo.lock', 'build.rs', 'LICENSE', 'README.md']) files.set(name, sourceRead(name));
  files.set('modules/voice-input.json', sourceRead('modules/voice-input.json'));
  const cargo = sourceRead('Cargo.toml').toString('utf8');
  files.set('Cargo.upstream.toml', Buffer.from(cargo));
  const library = cargo.replace('[package]', '[package]\nbuild = false\nautobins = false')
    .replace(/\[\[bin\]\][\s\S]*?(?=\[dependencies\])/, '')
    .replace(/\[target\.'cfg\(windows\)'\.build-dependencies\][\s\S]*?(?=\[profile\.release\])/, '');
  if (library === cargo || library.includes('[[bin]]') || library.includes('winresource')) throw Error('Не удалось подготовить Cargo.toml');
  files.set('Cargo.toml', Buffer.from(library));
  return files;
}
function verify() {
  const manifest = JSON.parse(read(manifestPath));
  const actual = walk(vendor).filter(n => n !== 'manifest.json');
  const names = Object.keys(manifest.files).sort();
  if (JSON.stringify(actual) !== JSON.stringify(names)) throw Error('Состав vendor/voice не совпадает с manifest.json');
  for (const name of names) if (hash(read(path.join(vendor, name))) !== manifest.files[name]) throw Error(`SHA-256: ${name}`);
  return manifest;
}
if (process.argv.includes('--check') || process.argv.includes('--check-source')) {
  const manifest = verify();
  if (process.argv.includes('--check-source')) {
    const files = expected();
    if (files.size !== Object.keys(manifest.files).length) throw Error('Изменился состав исходников Voice');
    for (const [name, data] of files) if (manifest.files[name] !== hash(data)) throw Error(`Voice изменён: ${name}`);
  }
  console.log('Voice vendor проверен');
} else {
  const files = expected();
  const old = fs.existsSync(manifestPath) ? verify() : null;
  if (old) for (const name of Object.keys(old.files)) if (!files.has(name)) {
    const target = path.resolve(vendor, name);
    if (!target.startsWith(vendor + path.sep)) throw Error('Недопустимый путь');
    fs.unlinkSync(target);
  }
  for (const [name, data] of files) {
    const target = path.join(vendor, name);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, data);
  }
  const revision = execFileSync('git', ['-C', source, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
  const sums = Object.fromEntries([...files].sort(([a], [b]) => a.localeCompare(b, 'en')).map(([name, data]) => [name, hash(data)]));
  fs.writeFileSync(manifestPath, JSON.stringify({ format: 1, source: 'kikita-wow/kikita-wow-voice-input', baseRevision: revision,
    license: 'GPL-3.0-or-later', files: sums }, null, 2) + '\n');
  verify();
  console.log(`Синхронизировано файлов Voice: ${files.size}`);
}
