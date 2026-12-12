// Run the editor functions directly, without access to rex or an AI account.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const read = (path) => fs.readFileSync(new URL(path, import.meta.url), 'utf8');
const script = read('../src/posters.html').split('<script>')[1].split('</script>')[0];
const context = vm.createContext({ document: { getElementById: () => ({ getContext: () => ({}) }) } });
vm.runInContext(script.slice(0, script.lastIndexOf('task(init)')), context);

// Rating fields of Tears of Steel from rex tests/catalog_ui.json. The top-level rating repeats
// the only known audience score. Nothing here gives us a second, critic score.
const movie = JSON.parse(read('fixtures/poster-rating.json'));
assert.equal(JSON.stringify(context.badges({ ...movie, badges: [] })), '[["TMDb","TMDb 5.7"]]');

// A reference toggle left on from a previous title should not send empty image bytes.
vm.runInContext(
  `
  selected = { id: '42' };
  base = '';
  settings = () => ({ style: 'ink', reference: true });
  api = async (action, body) => { globalThis.sent = body; return { image: 'preview' }; };
  use = async () => {};
`,
  context,
);
await context.generate(0);
assert.equal(context.sent.reference, null);
console.log('PASS rating labels and missing reference fallback');
