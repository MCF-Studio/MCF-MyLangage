// Test du module WebAssembly réel (CI : job « web ») :
//   cargo build -p mcf-web --release --target wasm32-unknown-unknown
//   node compiler/web/tests/wasm_smoke.mjs target/wasm32-unknown-unknown/release/mcf_web.wasm
// Vérifie : aucun import (le module ne demande rien à la page), les exports de l'ABI, un clic,
// et qu'une récursion trop profonde donne MCF0406 avant que la pile du moteur JS ne déborde.
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';

const mod = await WebAssembly.compile(readFileSync(process.argv[2]));
assert.deepEqual(WebAssembly.Module.imports(mod), [], 'le module ne doit rien importer');
const names = WebAssembly.Module.exports(mod).map(e => e.name).sort();
assert.deepEqual(names, ['mcf_event', 'mcf_frame', 'mcf_input', 'mcf_open', 'mcf_output', 'mcf_tick', 'memory']);

const { exports: x } = await WebAssembly.instantiate(mod, {});
const enc = new TextEncoder(), dec = new TextDecoder();
function call(fn, req, ...args) {
  if (req !== undefined) {
    const b = enc.encode(JSON.stringify(req));
    const p = x.mcf_input(b.length);
    new Uint8Array(x.memory.buffer, p, b.length).set(b);
  }
  const len = x[fn](...args);
  return JSON.parse(dec.decode(new Uint8Array(x.memory.buffer, x.mcf_output(), len)));
}

const code = `n: Int = 0;
func descendre(_k: Int): Int { if (_k == 0) then { return 0; } return 1 + descendre(_k - 1); }
func profond(): Void { n = descendre(450); }
func trop(): Void { n = descendre(100000); }`;
const ui = `import n;
import profond;
import trop;
ui App { view { Window(title: "T") { Text("n = " + n); Button("P", onClick: profond); Button("T", onClick: trop); } } }`;

const first = call('mcf_open', { files: [{ name: 'a.mcf', text: code }, { name: 'a.uimcf', text: ui }] });
assert.equal(first.ok, true, JSON.stringify(first));
const [profond, trop] = first.changes.filter(c => c.op === 'create' && c.kind === 'Button').map(c => c.id);

let r = call('mcf_event', { id: profond, event: 'click' });
assert.equal(r.error, null, JSON.stringify(r.error));
assert.deepEqual(r.changes.map(c => c.value), ['n = 450']);

r = call('mcf_event', { id: trop, event: 'click' });
assert.equal(r.error?.id, 'MCF0406', JSON.stringify(r));

const refused = call('mcf_open', { files: [{ name: 'a.mcf', text: 'x: Int = "a";' }] });
assert.equal(refused.ok, false);
console.log('wasm : ok');
