// Self-check for the page edges. Run: node web/pages.test.ts
import assert from "node:assert"
import { MOST, edgesOf } from "./pages.ts"

// One page: nothing before, nothing after.
assert.deepEqual(edgesOf(800, 10, []), { left: [], right: [], page: 0, pages: 1 })
// Five pages, on the third: two on each side, the nearest first.
const five = edgesOf(5 * 2400, 2 * 2400 + 5, [100, 4 * 2400 + 1])
assert.deepEqual([five.left.length, five.right.length], [2, 2])
assert.deepEqual(five.left.map((e) => e.red), [false, true])
assert.deepEqual(five.right.map((e) => e.red), [false, true])
// 204 pages: never more than fit, and every page but this one is in exactly one edge.
for (const pos of [0, 3e4, 244_000, 489_000]) {
  const { left, right, page, pages } = edgesOf(489_871, pos, [])
  assert.ok(left.length <= MOST && right.length <= MOST)
  const seen = [...left, ...right].reduce((n, e) => n + (e.to - e.from) / 2400, 0)
  assert.equal(seen, pages - 1, `page ${page}`)
}
// A mark at the very end of the text belongs to the last page.
assert.equal(edgesOf(4800, 0, [4800]).right[0].red, true)
console.log("pages: ok")
