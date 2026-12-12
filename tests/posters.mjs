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

// The preview reference option left on from a previous title should not send empty image bytes.
vm.runInContext(
  `
  selected = { id: '42' };
  base = '';
  settings = () => ({ style: 'ink', source: 'base' });
  api = async (action, body) => { globalThis.sent = body; return { image: 'preview' }; };
  use = async () => {};
`,
  context,
);
await context.generate(0);
assert.equal(context.sent.reference, null);
console.log('PASS rating labels and missing reference fallback');

// Both fresh previews and already-applied AI artwork have a different clean base.
// Each new take must still start from the original, even across a batch.
vm.runInContext(
  `
  info = {original:'original', base:'saved', current:'decorated'};
  base = 'previous preview';
  settings = () => ({ style: 'anime', source: 'original' });
  use = async data => {base = data};
`,
  context,
);
for (const variant of [0, 123]) {
  await context.generate(variant);
  assert.equal(context.sent.reference, 'original');
  assert.equal(context.sent.variant, variant);
  assert.equal(context.sent.restyle, true);
}
vm.runInContext("info.original = ''", context);
await assert.rejects(context.generate(0), /no original poster/i);
vm.runInContext("settings = () => ({style:'', source:'new'})", context);
await assert.rejects(context.generate(0), /prompt/i);
console.log('PASS original poster variations and missing input checks');

const opts = { style: 'woodcut', source: 'original' };
for (const id of ['one', 'two']) {
  const request = context.generationRequest(id, opts, { original: id }, 'different image');
  assert.equal(request.reference, id);
  assert.equal(request.style, 'woodcut');
}
assert.equal(context.generationRequest('42', { ...opts, source: 'new' }, {}, 'upload').reference, null);
assert.equal(context.generationRequest('42', { ...opts, source: 'base' }, {}, 'upload').reference, 'upload');
console.log('PASS per-title batch references and opt-in image sharing');
