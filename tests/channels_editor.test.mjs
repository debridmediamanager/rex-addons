// The channel editor (src/channels.html) writes the lines of the Channels addon's "My channels"
// setting. Each choice it offers must come out of the addon's own reading of the line it wrote.
//
//     node --test tests/                 # CHANNELS_EDITOR=<a channels.html> for another copy
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const root = new URL("..", import.meta.url);
const page = readFileSync(process.env.CHANNELS_EDITOR || new URL("src/channels.html", root), "utf8");
const addon = readFileSync(new URL("addons/channels/main.js", root), "utf8");

/** The source between two markers, run in a context of its own, with `names` handed back. */
function load(source, from, to, names) {
  const start = source.indexOf(from), end = source.indexOf(to, start);
  assert.ok(start >= 0 && end > start, `${from} ... ${to}`);
  const context = vm.createContext({});
  vm.runInContext(`${source.slice(start, end)}\nthis.out = { ${names.join(", ")} };`, context);
  return context.out;
}

const editor = load(page, "// ---- a channel line", "// ---- the library", ["parseLine", "lineOf"]);
const reader = load(addon, "// ---- channel definitions", "/** The titles a channel may play", ["parseLine"]);
const DEFAULTS = { filler: "Commercials", slot: 30, late: "21:00" };

/** What the editor writes for a channel, as the addon reads it. */
function written(change) {
  const channel = { ...editor.parseLine("20 Mix:"), ...change };
  // Through JSON: the context's arrays are of another realm, which deepEqual tells apart.
  return JSON.parse(JSON.stringify(reader.parseLine(editor.lineOf(channel), DEFAULTS)));
}

test("every choice comes back as the addon reads it", () => {
  const read = written({ libraries: ["Movies"], genres: ["Comedy", "Western"], collections: ["Noir"], shows: ["Cartoon Hour"],
    movies: ["Alpha"], ratings: ["PG", "G"], years: "1980-1999", order: "block", block: 2, slot: "15", filler: "Trailers",
    daily: [{ time: "20:00", show: "Cartoon Hour" }], late: "22:30" });
  assert.deepEqual(read.libraries, ["movies"]);
  assert.deepEqual(read.genres, ["comedy", "western"]);
  assert.deepEqual(read.collections, ["noir"]);
  assert.deepEqual(read.shows, ["cartoon hour"]);
  assert.deepEqual(read.movies, ["alpha"]);
  assert.deepEqual(read.ratings, ["PG", "G"]);
  assert.deepEqual(read.years, [1980, 1999]);
  assert.equal(read.order, "block");
  assert.equal(read.block, 2);
  assert.equal(read.slot, 15);
  assert.equal(read.filler, "Trailers");
  assert.deepEqual(read.daily, [{ minute: 20 * 60, show: "cartoon hour" }]);
  assert.equal(read.late, "22:30");
});

test("left to the settings, a choice is the addon's default", () => {
  const read = written({});
  assert.equal(read.filler, "Commercials");
  assert.equal(read.slot, 30);
  assert.equal(read.late, "21:00");
});

// "None" was written as nothing: the line left filler out and the channel played the default.
test("no filler is no filler, not the default", () => {
  assert.equal(written({ filler: "" }).filler, "");
});

test("a line the editor reads it writes again unchanged", () => {
  for (const line of ["20 Cartoons: genres=Animation; shows=Animaniacs, Tiny Toons; order=block 2",
                      "21 80s Movies: library=Movies; years=1980-1989; slot=30; filler=Commercials",
                      "22 Evenings: genres=Comedy; daily=20:00 Firefly, 21:00 Frasier",
                      "23 Quiet: filler="]) {
    assert.equal(editor.lineOf(editor.parseLine(line)), line);
  }
});
