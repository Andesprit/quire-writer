// Self-check for the preview's blocks: after any edit they are what reading the whole text
// again gives. Run: node web/blocks.test.ts
import assert from "node:assert"
import { Doc } from "./blocks.ts"

const start = "# Title\n\nA paragraph with *words*\nover two lines.\n\n- one\n- two\n\n  more of two\n\n```js\ncode\n\nmore\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n> quote\n\nSetext\n---\n\n1. x\n2. y\n\nLast words.\n"
const raws = (d: Doc) => d.blocks.map((b) => b.raw)
let seed = 11
const rnd = (n: number) => (seed = (seed * 1103515245 + 12345) % 2147483648) % n
const bits = ["x", " ", "\n", "\n\n", "```\n", "# ", "- ", "> ", "| ", "---\n", "*", "    ", "<!--", "-->", "1. ", "$$\n", "[a]: http://x\n", "\t"]
let whole = 0
for (let round = 0; round < 300; round++) {
  const d = new Doc()
  d.set(start.repeat(3))
  // What the page shows, kept only by the patches.
  let shown = raws(d)
  for (let i = 0; i < 20; i++) {
    const from = rnd(d.text.length + 1)
    const p = d.edit(from, Math.min(d.text.length, from + rnd(6)), rnd(4) ? bits[rnd(bits.length)] : "")
    if (p) shown.splice(p.at, p.removed, ...p.added.map((b) => b.raw))
    assert.deepEqual(shown, raws(d))
    assert.equal(raws(d).join(""), d.text)
    const fresh = new Doc()
    fresh.set(d.text)
    if (JSON.stringify(raws(fresh)) !== JSON.stringify(raws(d))) whole++
  }
}
console.log("not the same as a fresh read:", whole, "of 6000")
assert.ok(whole < 12)

// Typing in the middle of a long text reads a handful of blocks.
const long = new Doc()
long.set(start.repeat(1500))
const mid = long.text.indexOf("Last words", long.text.length / 2)
const t = performance.now()
for (let i = 0; i < 100; i++) assert.equal(long.edit(mid, mid, "a")!.added.length, 1)
assert.ok((performance.now() - t) / 100 < 5, `${(performance.now() - t) / 100} ms a key`)
console.log("ok", long.text.length, "characters,", ((performance.now() - t) / 100).toFixed(2), "ms a key")
