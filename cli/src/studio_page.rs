//! Page de l'atelier (`mcf studio`) : onglets **Aperçu** et **Code**.
//!
//! Aucune dépendance externe : l'éditeur est une zone de texte posée sur une copie colorée du
//! même texte (coloration, erreurs soulignées). Le code tapé est vérifié par le serveur local
//! (`/check`, mêmes diagnostics que `mcf check`) ; Ctrl+S enregistre (`/save`) et recharge
//! l'aperçu. Le texte des fichiers n'est jamais interprété comme du HTML (`textContent`, ou
//! échappé avant coloration).

use crate::html::escape;

pub fn page(title: &str, key: &str) -> String {
    let mut out = String::new();
    out.push_str(
        "<!doctype html>\n<html lang=\"fr\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; \
script-src 'unsafe-inline'; connect-src 'self'; frame-src 'self'\">\n<title>Atelier MCF – ",
    );
    out.push_str(&escape(title));
    out.push_str("</title>\n<style>");
    out.push_str(CSS);
    out.push_str("</style>\n</head>\n<body>\n");
    out.push_str(&BODY.replace("{TITLE}", &escape(title)));
    out.push_str("<script>const KEY=\"");
    // Clé en hexadécimal : rien à échapper.
    out.push_str(key);
    out.push_str("\";\n");
    out.push_str(JS);
    out.push_str("</script>\n</body>\n</html>\n");
    out
}

const BODY: &str = r#"<header>
  <b class="brand">MCF</b><span class="project">{TITLE}</span>
  <nav>
    <button type="button" class="tab active" data-tab="preview">Aperçu</button>
    <button type="button" class="tab" data-tab="code">Code <span id="badge"></span></button>
  </nav>
  <span id="status"></span>
</header>
<main>
  <section id="tab-preview" class="pane active">
    <iframe id="preview" title="Aperçu de l'interface"></iframe>
    <div id="console-wrap"><div class="bar">Console <button type="button" id="clear-console">Effacer</button></div><pre id="console"></pre></div>
  </section>
  <section id="tab-code" class="pane">
    <aside id="files">
      <div class="bar">Fichiers</div>
      <ul id="file-list"></ul>
      <button type="button" id="new-file">+ Nouveau fichier</button>
      <div class="help">Ctrl+S : enregistrer<br>Tab / Maj+Tab : indenter<br>Ctrl+/ : commenter<br>Ctrl+D : dupliquer la ligne</div>
    </aside>
    <div id="editor-col">
      <div class="bar"><span id="file-name">—</span><span id="cursor"></span><button type="button" id="save">Enregistrer</button></div>
      <div id="editor">
        <div id="gutter"><div id="gutter-inner"></div></div>
        <div id="code-area">
          <pre id="hl" aria-hidden="true"></pre>
          <textarea id="src" spellcheck="false" autocomplete="off" autocapitalize="off" wrap="off" aria-label="Code source"></textarea>
        </div>
      </div>
      <div id="problems-wrap"><div class="bar">Problèmes <span id="problem-count"></span></div><ul id="problems"></ul></div>
    </div>
  </section>
</main>
"#;

const CSS: &str = r#"
:root{--bg:#11111b;--panel:#181825;--panel2:#1e1e2e;--line:#313244;--text:#cdd6f4;--dim:#7f849c;
--accent:#cba6f7;--err:#f38ba8;--warn:#f9e2af;--ok:#a6e3a1;--mono:ui-monospace,'Cascadia Code',Consolas,monospace}
*{box-sizing:border-box}
html,body{margin:0;height:100%;background:var(--bg);color:var(--text);font:14px/1.4 system-ui,'Segoe UI',sans-serif}
body{display:flex;flex-direction:column}
header{display:flex;align-items:center;gap:14px;padding:6px 12px;background:var(--panel);border-bottom:1px solid var(--line)}
.brand{color:var(--accent);letter-spacing:1px}
.project{color:var(--dim);font-family:var(--mono);font-size:12px}
nav{display:flex;gap:4px;margin-left:12px}
.tab{font:inherit;color:var(--dim);background:none;border:1px solid transparent;border-radius:6px;padding:4px 14px;cursor:pointer}
.tab:hover{color:var(--text)}
.tab.active{color:var(--text);background:var(--panel2);border-color:var(--line)}
#badge{display:inline-block;min-width:18px;padding:0 5px;border-radius:9px;font-size:11px;text-align:center}
#badge.err{background:var(--err);color:#11111b}
#badge.warn{background:var(--warn);color:#11111b}
#status{margin-left:auto;color:var(--dim);font-size:12px}
#status.err{color:var(--err)}#status.ok{color:var(--ok)}
main{flex:1;min-height:0;position:relative}
.pane{position:absolute;inset:0;display:none}
.pane.active{display:flex}
#tab-preview{flex-direction:column}
#preview{flex:1;border:0;background:var(--bg);width:100%}
#console-wrap{height:140px;display:flex;flex-direction:column;border-top:1px solid var(--line)}
#console{flex:1;margin:0;padding:6px 12px;overflow:auto;font:12px/1.5 var(--mono);color:var(--text);background:var(--panel)}
.bar{display:flex;align-items:center;gap:10px;padding:4px 10px;background:var(--panel);color:var(--dim);font-size:12px;border-bottom:1px solid var(--line)}
.bar button,#new-file{font:inherit;color:var(--text);background:var(--panel2);border:1px solid var(--line);border-radius:5px;padding:2px 10px;cursor:pointer}
.bar button{margin-left:auto}
#tab-code{flex-direction:row}
#files{width:210px;display:flex;flex-direction:column;background:var(--panel);border-right:1px solid var(--line)}
#file-list{list-style:none;margin:0;padding:4px 0;overflow:auto;flex:1}
#file-list li{padding:3px 12px;cursor:pointer;font:12px/1.6 var(--mono);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#file-list li:hover{background:var(--panel2)}
#file-list li.active{background:var(--line);color:#fff}
#file-list li .dot{color:var(--warn)}
#file-list li .n{float:right;font-size:10px;padding:0 5px;border-radius:7px;background:var(--err);color:#11111b;margin-top:3px}
#new-file{margin:8px}
.help{padding:8px 12px;color:var(--dim);font-size:11px;line-height:1.6;border-top:1px solid var(--line)}
#editor-col{flex:1;min-width:0;display:flex;flex-direction:column}
#file-name{font-family:var(--mono);color:var(--text)}
#cursor{font-family:var(--mono)}
#editor{flex:1;min-height:0;display:flex;background:var(--bg)}
#gutter{width:52px;overflow:hidden;background:var(--bg);border-right:1px solid var(--line);position:relative}
#gutter-inner{position:absolute;left:0;right:0;top:0;padding:10px 8px 10px 0;text-align:right;font:13px/20px var(--mono);color:#585b70}
#gutter-inner div.e{color:var(--err)}#gutter-inner div.w{color:var(--warn)}
#gutter-inner div.cur{color:var(--text)}
#code-area{flex:1;position:relative;min-width:0}
#hl,#src{position:absolute;inset:0;margin:0;padding:10px 14px;border:0;font:13px/20px var(--mono);tab-size:4;
white-space:pre;overflow:auto;letter-spacing:0}
#hl{color:var(--text);pointer-events:none;overflow:hidden}
#src{color:transparent;background:transparent;caret-color:#f5e0dc;resize:none;outline:none}
#src::selection{background:rgba(137,180,250,.3);color:transparent}
#hl .k{color:#cba6f7}#hl .t{color:#f9e2af}#hl .s{color:#a6e3a1}#hl .n{color:#fab387}#hl .c{color:#6c7086;font-style:italic}
#hl .l{color:#94e2d5}#hl .col{color:#f5c2e7}#hl .p{color:#89b4fa}#hl .b{color:#9399b2}
#hl .e{text-decoration:underline wavy var(--err);text-underline-offset:3px}
#hl .w{text-decoration:underline wavy var(--warn);text-underline-offset:3px}
#problems-wrap{height:150px;display:flex;flex-direction:column;border-top:1px solid var(--line)}
#problems{list-style:none;margin:0;padding:0;overflow:auto;flex:1;background:var(--panel);font-size:12px}
#problems li{padding:4px 12px;cursor:pointer;border-bottom:1px solid #1e1e2e}
#problems li:hover{background:var(--panel2)}
#problems .sev{font-weight:700;margin-right:6px}
#problems .error .sev{color:var(--err)}#problems .warning .sev{color:var(--warn)}
#problems .where{color:var(--dim);font-family:var(--mono);margin-right:8px}
#problems .more{color:var(--dim);margin-top:2px;padding-left:14px;white-space:pre-wrap}
#problems .none{color:var(--ok);cursor:default}
"#;

const JS: &str = r#"
'use strict';
const $ = id => document.getElementById(id);
const src = $('src'), hl = $('hl'), gutter = $('gutter-inner');
const statusEl = $('status');
const q = path => path + (path.includes('?') ? '&' : '?') + 'k=' + KEY;

// ------------------------------------------------------------------ onglets
function showTab(name) {
  document.querySelectorAll('.tab').forEach(t => t.classList.toggle('active', t.dataset.tab === name));
  document.querySelectorAll('.pane').forEach(p => p.classList.toggle('active', p.id === 'tab-' + name));
  if (name === 'code') src.focus();
  history.replaceState(null, '', '#' + name);
}
document.querySelectorAll('.tab').forEach(t => t.addEventListener('click', () => showTab(t.dataset.tab)));

function setStatus(text, kind) {
  statusEl.textContent = text;
  statusEl.className = kind || '';
}

// ------------------------------------------------------------------ aperçu et console
const preview = $('preview');
function reloadPreview() { preview.src = q('/preview'); }
reloadPreview();

let consoleEnd = 0;
async function pollConsole() {
  try {
    const r = await fetch(q('/console?from=' + consoleEnd));
    const d = await r.json();
    if (d.text) {
      const c = $('console');
      const atBottom = c.scrollTop + c.clientHeight >= c.scrollHeight - 4;
      c.textContent += d.text;
      if (c.textContent.length > 200000) c.textContent = c.textContent.slice(-100000);
      if (atBottom) c.scrollTop = c.scrollHeight;
    }
    consoleEnd = d.end;
  } catch (_) {}
}
setInterval(pollConsole, 700);
$('clear-console').addEventListener('click', () => { $('console').textContent = ''; });

// ------------------------------------------------------------------ fichiers
// name → {text, saved}
const files = new Map();
let current = null;
let problems = [];

async function loadFiles() {
  const r = await fetch(q('/files'));
  const d = await r.json();
  for (const f of d.files) {
    const old = files.get(f.name);
    if (!old || old.text === old.saved) files.set(f.name, {text: f.text, saved: f.text});
    else old.saved = f.text;
  }
  if (!current || !files.has(current)) {
    const names = [...files.keys()];
    // Premier fichier ouvert : rien à garder de la zone de texte, qui est vide.
    current = null;
    openFile(names.find(n => n.endsWith('.uimcf')) || names[0] || null, false);
  } else {
    openFile(current, true);
  }
  scheduleCheck(0);
}

function dirty(name) { const f = files.get(name); return f && f.text !== f.saved; }

function renderFileList() {
  const ul = $('file-list');
  ul.replaceChildren();
  const counts = {};
  for (const p of problems) if (p.severity === 'error' && p.file) counts[p.file] = (counts[p.file] || 0) + 1;
  for (const name of [...files.keys()].sort()) {
    const li = document.createElement('li');
    li.title = name;
    if (name === current) li.className = 'active';
    if (counts[name]) { const n = document.createElement('span'); n.className = 'n'; n.textContent = counts[name]; li.appendChild(n); }
    if (dirty(name)) { const d = document.createElement('span'); d.className = 'dot'; d.textContent = '● '; li.appendChild(d); }
    li.appendChild(document.createTextNode(name));
    li.addEventListener('click', () => openFile(name));
    ul.appendChild(li);
  }
}

function openFile(name, keepScroll) {
  if (current && files.has(current) && !keepScroll) files.get(current).text = src.value;
  current = name;
  $('file-name').textContent = name || '—';
  const f = name ? files.get(name) : null;
  if (src.value !== (f ? f.text : '')) {
    src.value = f ? f.text : '';
    if (!keepScroll) { src.selectionStart = src.selectionEnd = 0; src.scrollTop = 0; src.scrollLeft = 0; }
  }
  src.disabled = !f;
  renderFileList();
  render();
}

$('new-file').addEventListener('click', () => {
  const name = prompt('Nom du fichier (ex. : ecran.uimcf, logique.mcf, reglages.cfg) :');
  if (!name) return;
  if (!/\.(mcf|uimcf|cfg)$/.test(name)) { alert('Extension attendue : .mcf, .uimcf ou .cfg'); return; }
  if (files.has(name)) { openFile(name); return; }
  const starter = name.endsWith('.uimcf')
    ? 'ui Ecran {\n    view {\n        Window(title: "Mon écran", padding: 24, gap: 12) {\n            Text("Bonjour !");\n        }\n    }\n}\n'
    : name.endsWith('.cfg') ? '{\n}\n' : '';
  files.set(name, {text: starter, saved: null});
  openFile(name);
  showTab('code');
});

// ------------------------------------------------------------------ coloration
const KEYWORDS = new Set(('func struct enum scope import config as event on emit if then else while for foreach in do return ' +
  'break continue is self start await true false ui view prop state style bind meta').split(' '));
const TOKEN = /(\/\/[^\n]*|\/\*[\s\S]*?(?:\*\/|$))|("(?:[^"\\\n]|\\.)*"?)|(#[0-9a-fA-F]{3,8}\b)|(\b\d+(?:\.\d+)?\b)|(\b[A-Za-z_][A-Za-z0-9_]*\b)|([{}()\[\];,])/g;

function tokens(text) {
  const out = [];
  TOKEN.lastIndex = 0;
  let m;
  while ((m = TOKEN.exec(text))) {
    let cls = null;
    if (m[1]) cls = 'c';
    else if (m[2]) cls = 's';
    else if (m[3]) cls = 'col';
    else if (m[4]) cls = 'n';
    else if (m[5]) {
      const w = m[5];
      if (KEYWORDS.has(w)) cls = 'k';
      else if (/^[A-Z]/.test(w)) cls = 't';
      else if (w[0] === '_') cls = 'l';
      else if (text[TOKEN.lastIndex] === ':' && text[TOKEN.lastIndex + 1] !== ':') cls = 'p';
    } else if (m[6]) cls = 'b';
    if (cls) out.push([m.index, m.index + m[0].length, cls]);
  }
  return out;
}

function esc(s) { return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;'); }

// Position (ligne, colonne en caractères, à partir de 1) → indice dans le texte.
function offsetOf(text, line, col) {
  let i = 0;
  for (let l = 1; l < line; l++) { const n = text.indexOf('\n', i); if (n < 0) return text.length; i = n + 1; }
  let c = 1;
  while (c < col && i < text.length && text[i] !== '\n') { i += text.codePointAt(i) > 0xffff ? 2 : 1; c++; }
  return i;
}

function fileProblems() { return problems.filter(p => p.file === current && p.start); }

function render() {
  const text = src.value;
  const marks = [];
  for (const p of fileProblems()) {
    let a = offsetOf(text, p.start.line, p.start.column), b = offsetOf(text, p.end.line, p.end.column);
    if (b <= a) b = Math.min(text.length, a + 1);
    marks.push([a, b, p.severity === 'error' ? 'e' : 'w']);
  }
  const toks = tokens(text);
  const cuts = new Set([0, text.length]);
  for (const [a, b] of toks) { cuts.add(a); cuts.add(b); }
  for (const [a, b] of marks) { cuts.add(a); cuts.add(b); }
  const points = [...cuts].sort((x, y) => x - y);
  let html = '', ti = 0;
  for (let k = 0; k + 1 < points.length; k++) {
    const a = points[k], b = points[k + 1];
    while (ti < toks.length && toks[ti][1] <= a) ti++;
    const cls = [];
    if (ti < toks.length && toks[ti][0] <= a) cls.push(toks[ti][2]);
    for (const m of marks) if (m[0] <= a && a < m[1]) { cls.push(m[2]); break; }
    const piece = esc(text.slice(a, b));
    html += cls.length ? '<span class="' + cls.join(' ') + '">' + piece + '</span>' : piece;
  }
  hl.innerHTML = html + '\n';
  renderGutter();
  syncScroll();
}

function renderGutter() {
  const lines = src.value.split('\n').length;
  const sev = {};
  for (const p of fileProblems()) {
    const l = p.start.line;
    if (p.severity === 'error' || !sev[l]) sev[l] = p.severity === 'error' ? 'e' : 'w';
  }
  const curLine = src.value.slice(0, src.selectionStart).split('\n').length;
  let html = '';
  for (let i = 1; i <= lines; i++) {
    const c = [sev[i], i === curLine ? 'cur' : ''].filter(Boolean).join(' ');
    html += c ? '<div class="' + c + '">' + (sev[i] ? '● ' : '') + i + '</div>' : '<div>' + i + '</div>';
  }
  gutter.innerHTML = html;
}

function syncScroll() {
  hl.scrollTop = src.scrollTop;
  hl.scrollLeft = src.scrollLeft;
  gutter.style.transform = 'translateY(' + (-src.scrollTop) + 'px)';
}

function showCursor() {
  const before = src.value.slice(0, src.selectionStart);
  const line = before.split('\n').length;
  const col = before.length - before.lastIndexOf('\n');
  $('cursor').textContent = 'ligne ' + line + ', colonne ' + col;
  renderGutter();
}

src.addEventListener('scroll', syncScroll);
src.addEventListener('input', () => {
  if (!current) return;
  files.get(current).text = src.value;
  render();
  renderFileList();
  scheduleCheck(350);
});
['keyup', 'click', 'select'].forEach(e => src.addEventListener(e, showCursor));

// ------------------------------------------------------------------ édition au clavier
// `insertText` garde l'historique d'annulation (Ctrl+Z) du navigateur.
function insert(text) {
  if (!document.execCommand('insertText', false, text)) src.setRangeText(text, src.selectionStart, src.selectionEnd, 'end');
}

function lineStart(i) { return src.value.lastIndexOf('\n', i - 1) + 1; }

function selectLines() {
  const a = lineStart(src.selectionStart);
  let b = src.value.indexOf('\n', Math.max(src.selectionEnd - (src.selectionEnd > src.selectionStart ? 1 : 0), src.selectionStart));
  if (b < 0) b = src.value.length;
  return [a, b];
}

function replaceLines(fn) {
  const [a, b] = selectLines();
  const lines = src.value.slice(a, b).split('\n');
  src.setSelectionRange(a, b);
  insert(lines.map(fn).join('\n'));
  src.setSelectionRange(a, a + lines.map(fn).join('\n').length);
}

src.addEventListener('keydown', e => {
  const ctrl = e.ctrlKey || e.metaKey;
  // Ctrl+S : traité par le gestionnaire du document.
  if (ctrl && e.key.toLowerCase() === 's') return;
  if (e.key === 'Tab') {
    e.preventDefault();
    if (e.shiftKey) replaceLines(l => l.replace(/^ {1,4}/, ''));
    else if (src.selectionStart !== src.selectionEnd && src.value.slice(src.selectionStart, src.selectionEnd).includes('\n')) replaceLines(l => '    ' + l);
    else insert('    ');
    return;
  }
  if (ctrl && e.key === '/') {
    e.preventDefault();
    const [a, b] = selectLines();
    const all = src.value.slice(a, b).split('\n').filter(l => l.trim()).every(l => /^\s*\/\//.test(l));
    replaceLines(l => all ? l.replace(/^(\s*)\/\/ ?/, '$1') : (l.trim() ? l.replace(/^(\s*)/, '$1// ') : l));
    return;
  }
  if (ctrl && e.key.toLowerCase() === 'd') {
    e.preventDefault();
    const [a, b] = selectLines();
    const block = src.value.slice(a, b);
    src.setSelectionRange(b, b);
    insert('\n' + block);
    return;
  }
  if (e.key === 'Enter' && !ctrl) {
    e.preventDefault();
    const a = lineStart(src.selectionStart);
    const line = src.value.slice(a, src.selectionStart);
    let indent = line.match(/^\s*/)[0];
    const before = line.trimEnd();
    const after = src.value[src.selectionEnd];
    if (before.endsWith('{') || before.endsWith('(')) {
      if ((before.endsWith('{') && after === '}') || (before.endsWith('(') && after === ')')) {
        insert('\n' + indent + '    \n' + indent);
        const pos = src.selectionStart - indent.length - 1;
        src.setSelectionRange(pos, pos);
        return;
      }
      indent += '    ';
    }
    insert('\n' + indent);
    return;
  }
  if (e.key === '}' && !ctrl) {
    const a = lineStart(src.selectionStart);
    const line = src.value.slice(a, src.selectionStart);
    if (/^\s+$/.test(line) && src.selectionStart === src.selectionEnd) {
      e.preventDefault();
      src.setSelectionRange(a, src.selectionStart);
      insert(line.slice(Math.min(4, line.length)) + '}');
    }
    return;
  }
  const pairs = {'{': '}', '(': ')', '[': ']', '"': '"'};
  if (pairs[e.key] && !ctrl && src.selectionStart === src.selectionEnd) {
    const next = src.value[src.selectionStart];
    if (e.key === '"' && next === '"') { e.preventDefault(); src.setSelectionRange(src.selectionStart + 1, src.selectionStart + 1); return; }
    if (!next || /[\s)\]};,]/.test(next)) {
      e.preventDefault();
      insert(e.key + pairs[e.key]);
      src.setSelectionRange(src.selectionStart - 1, src.selectionStart - 1);
    }
    return;
  }
  if ([')', ']'].includes(e.key) && src.value[src.selectionStart] === e.key && src.selectionStart === src.selectionEnd) {
    e.preventDefault();
    src.setSelectionRange(src.selectionStart + 1, src.selectionStart + 1);
  }
});

// ------------------------------------------------------------------ vérification
let checkTimer = null, checkSeq = 0;
function scheduleCheck(delay) {
  clearTimeout(checkTimer);
  checkTimer = setTimeout(check, delay);
}

async function check() {
  const seq = ++checkSeq;
  const body = JSON.stringify({files: [...files].map(([name, f]) => ({name, text: name === current ? src.value : f.text}))});
  try {
    const r = await fetch(q('/check'), {method: 'POST', headers: {'Content-Type': 'application/json'}, body});
    const d = await r.json();
    if (seq !== checkSeq || !d.problems) return;
    problems = d.problems;
    renderProblems();
    render();
    renderFileList();
  } catch (_) { setStatus('serveur injoignable (mcf studio arrêté ?)', 'err'); }
}

function renderProblems() {
  const ul = $('problems');
  ul.replaceChildren();
  const errors = problems.filter(p => p.severity === 'error').length;
  const warnings = problems.length - errors;
  const badge = $('badge');
  badge.textContent = problems.length ? String(problems.length) : '';
  badge.className = errors ? 'err' : (warnings ? 'warn' : '');
  $('problem-count').textContent = problems.length ? '(' + errors + ' erreur(s), ' + warnings + ' avertissement(s))' : '';
  if (!problems.length) {
    const li = document.createElement('li');
    li.className = 'none';
    li.textContent = '✓ Aucun problème';
    ul.appendChild(li);
    return;
  }
  const sorted = [...problems].sort((a, b) => (a.file === current ? 0 : 1) - (b.file === current ? 0 : 1));
  for (const p of sorted) {
    const li = document.createElement('li');
    li.className = p.severity;
    const sev = document.createElement('span');
    sev.className = 'sev';
    sev.textContent = p.id;
    const where = document.createElement('span');
    where.className = 'where';
    where.textContent = p.file ? p.file + (p.start ? ':' + p.start.line + ':' + p.start.column : '') : 'projet';
    li.append(sev, where, document.createTextNode(p.message));
    const extra = [p.expected && 'attendu : ' + p.expected, p.received && 'reçu : ' + p.received,
      p.note && 'chaîne : ' + p.note, p.suggestion && 'suggestion : ' + p.suggestion].filter(Boolean);
    if (extra.length) { const m = document.createElement('div'); m.className = 'more'; m.textContent = extra.join('\n'); li.appendChild(m); }
    li.addEventListener('click', () => goTo(p));
    ul.appendChild(li);
  }
}

function goTo(p) {
  if (!p.file || !files.has(p.file)) return;
  showTab('code');
  if (p.file !== current) openFile(p.file);
  if (!p.start) return;
  const a = offsetOf(src.value, p.start.line, p.start.column);
  src.focus();
  src.setSelectionRange(a, a);
  src.scrollTop = Math.max(0, (p.start.line - 5) * 20);
  syncScroll();
  showCursor();
}

// ------------------------------------------------------------------ enregistrement
async function save() {
  if (!current) return;
  files.get(current).text = src.value;
  const names = [...files.keys()].filter(dirty);
  if (!names.length) { setStatus('rien à enregistrer'); return; }
  for (const name of names) {
    const f = files.get(name);
    try {
      const r = await fetch(q('/save'), {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({name, text: f.text})});
      const d = await r.json();
      if (d.error) { setStatus(d.error, 'err'); return; }
      f.saved = f.text;
    } catch (_) { setStatus('enregistrement impossible : serveur injoignable', 'err'); return; }
  }
  renderFileList();
  const errors = problems.filter(p => p.severity === 'error').length;
  setStatus(names.length + ' fichier(s) enregistré(s)' + (errors ? ' — ' + errors + ' erreur(s) : l\'aperçu attend une correction' : ' — aperçu rechargé'), errors ? 'err' : 'ok');
  reloadPreview();
  await loadFiles();
}
$('save').addEventListener('click', save);
document.addEventListener('keydown', e => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') { e.preventDefault(); save(); }
});
window.addEventListener('beforeunload', e => {
  if (current) files.get(current).text = src.value;
  if ([...files.keys()].some(dirty)) { e.preventDefault(); e.returnValue = ''; }
});

showTab(location.hash === '#code' ? 'code' : 'preview');
loadFiles().catch(() => setStatus('serveur injoignable', 'err'));
"#;
