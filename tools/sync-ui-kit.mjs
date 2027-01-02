// UI-кит: копия эталона в ui-kit/reference и сгенерированные из неё токены и значки.
// Без ключей — взять эталон из макета и пересоздать; --check — код совпадает с копией (CI);
// --check-source — копия совпадает с эталоном соседней папки.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const kit = path.join(root, 'ui-kit');
const source = process.env.KIKITA_UI_SOURCE
  ?? path.resolve(root, '..', '..', 'experiments', 'kikita-wow-manager-lab', 'kit');
const text = file => fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n');
const reference = name => path.join(kit, 'reference', name);
const check = process.argv.includes('--check') || process.argv.includes('--check-source');

// Из эталона берутся tokens.css целиком и таблица значков из components.js.
function fromSource() {
  const js = text(path.join(source, 'components.js'));
  const icons = {};
  const table = js.slice(js.indexOf('var P = {'), js.indexOf('P.login = P.key'));
  for (const [, quoted, plain, body] of table.matchAll(/^\s+(?:'([\w-]+)'|([\w-]+)): '(.*)',?$/gm)) icons[quoted ?? plain] = body;
  const globe = js.match(/P\.globe = '(.*)';/);
  if (!globe || Object.keys(icons).length < 50) throw Error('Не найдены значки эталона');
  icons.globe = globe[1];
  return {
    'tokens.css': text(path.join(source, 'tokens.css')),
    'icons.json': JSON.stringify(icons, null, 2) + '\n',
  };
}

// SVG-элемент → команды пути.
function commands(svg) {
  const out = [];
  for (const [, tag, attrs] of svg.matchAll(/<(path|circle|rect)\s([^>]*?)\/>/g)) {
    const a = Object.fromEntries([...attrs.matchAll(/([\w-]+)="([^"]*)"/g)].map(m => [m[1], m[2]]));
    const n = k => Number(a[k] ?? 0);
    const f = v => String(Math.round(v * 1000) / 1000);
    // первая пара после m в отдельном элементе — абсолютная: иначе склейка сдвинет контур
    if (tag === 'path') out.push(a.d.replace(/^m\s*(-?[\d.]+)[ ,]*(-?(?:\d*\.)?\d+)[ ,]*(?=[-.\d])/, 'M$1 $2l').replace(/^m/, 'M').replace(/v\.01/g, 'v0.05'));
    else if (tag === 'circle') out.push(`M${f(n('cx') - n('r'))} ${f(n('cy'))}a${a.r} ${a.r} 0 1 0 ${f(2 * n('r'))} 0a${a.r} ${a.r} 0 1 0 ${f(-2 * n('r'))} 0`);
    else {
      const r = n('rx'), w = n('width') - 2 * r, h = n('height') - 2 * r;
      const arc = (dx, dy) => `a${f(r)} ${f(r)} 0 0 1 ${f(dx)} ${f(dy)}`;
      out.push(`M${f(n('x') + r)} ${a.y}h${f(w)}${arc(r, r)}v${f(h)}${arc(-r, r)}h${f(-w)}${arc(-r, -r)}v${f(-h)}${arc(r, -r)}z`);
    }
  }
  return out.join('');
}

function theme(css) {
  const block = selector => {
    const at = css.indexOf(selector);
    if (at < 0) throw Error(`Нет блока ${selector}`);
    const body = css.slice(css.indexOf('{', at) + 1, css.indexOf('\n}', at));
    return new Map([...body.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/--([\w-]+):\s*([^;]+);/g)].map(m => [m[1], m[2].trim()]));
  };
  const dark = block(':root[data-k-theme="dark"]');
  const light = block(':root[data-k-theme="light"]');
  const common = block('\n:root {');
  const lines = [];
  const add = (type, name, value) => lines.push(`    out property <${type}> ${name}: ${value};`);
  const pair = (type, name, d, l) => add(type, name, d === l ? d : type === 'color' ? `c(${d}, ${l})` : `root.light ? ${l} : ${d}`);
  for (const [name, value] of dark) {
    const other = light.get(name) ?? value;
    if (!name.startsWith('shadow-')) { pair('color', name, value, other); continue; }
    const split = v => v.match(/^0 (\d+px) (\d+px) (rgba\(.*\))$/);
    const d = split(value), l = split(other);
    if (!d || !l) throw Error(`Тень: ${name}`);
    pair('length', `${name}-y`, d[1], l[1]);
    pair('length', `${name}-blur`, d[2], l[2]);
    pair('color', `${name}-color`, d[3], l[3]);
  }
  for (const [name, value] of common) {
    if (name.startsWith('ease-')) continue; // кривые в Slint не бывают свойствами
    if (name.startsWith('font-')) add('string', name, name === 'font-sans' ? '"Segoe UI"' : '"Consolas"');
    else if (name.startsWith('z-')) add('int', name, value);
    else if (name.startsWith('dur')) add('duration', name, `root.motion ? ${value} : 0ms`);
    else add('length', name, value);
  }
  return `// Создаёт tools/sync-ui-kit.mjs из reference/tokens.css. Руками не править.
// Имена те же, что в эталоне. Кривые: ease-out = cubic-bezier(0.2, 0.8, 0.2, 1), ease-in-out = cubic-bezier(0.4, 0, 0.2, 1).
export global Theme {
    in-out property <bool> light;
    in-out property <bool> motion: true;
    // доля светлой темы; окно плавно меняет её (в global анимации запрещены)
    in-out property <float> t;
    pure function c(dark: color, lite: color) -> color { return lite.mix(dark, root.t); }
    // filter: brightness() эталона
    public pure function brightness(base: color, k: float) -> color { return k >= 1 ? base.brighter(k - 1) : base.darker(1 / k - 1); }

${lines.join('\n')}
}
`;
}

function iconTable(json) {
  const rows = Object.entries(JSON.parse(json)).map(([name, svg]) => `        if (n == "${name}") { return "${commands(svg)}"; }`);
  const names = Object.keys(JSON.parse(json)).map(n => `"${n}"`);
  return `// Создаёт tools/sync-ui-kit.mjs из reference/icons.json. Руками не править.
export global Icons {
    out property <[string]> names: [${names.join(', ')}];
    public pure function path(n: string) -> string {
${rows.join('\n')}
        return "";
    }
}
`;
}

// Цвета вне токенов в ките и программе запрещены.
function literals(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) literals(file);
    else if (entry.name.endsWith('.slint') && entry.name !== 'theme.slint') {
      const found = text(file).replace(/\/\/.*$/gm, '').match(/#[0-9a-fA-F]{3,8}\b|\brgba?\(/);
      if (found) throw Error(`Цвет вне токенов: ${path.relative(root, file)}: ${found[0]}`);
    }
  }
}

const copies = check
  ? Object.fromEntries(['tokens.css', 'icons.json'].map(n => [n, text(reference(n))]))
  : fromSource();
const generated = {
  'ui/theme.slint': theme(copies['tokens.css']),
  'ui/icons.slint': iconTable(copies['icons.json']),
};

if (check) {
  for (const [name, data] of Object.entries(generated)) {
    if (text(path.join(kit, name)) !== data) throw Error(`ui-kit/${name} расходится с эталоном: node tools/sync-ui-kit.mjs`);
  }
  literals(path.join(kit, 'ui'));
  literals(path.join(kit, 'gallery'));
  literals(path.join(root, 'app', 'ui'));
  if (process.argv.includes('--check-source')) {
    for (const [name, data] of Object.entries(fromSource())) {
      if (copies[name] !== data) throw Error(`Эталон изменился: ${name}`);
    }
  }
  console.log('UI-кит совпадает с эталоном');
} else {
  fs.mkdirSync(path.join(kit, 'reference'), { recursive: true });
  for (const [name, data] of Object.entries(copies)) fs.writeFileSync(reference(name), data);
  for (const [name, data] of Object.entries(generated)) fs.writeFileSync(path.join(kit, name), data);
  console.log('UI-кит обновлён из эталона');
}
