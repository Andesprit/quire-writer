// Self-check for keeping unsaved typing when the file changes on disk. Run: node web/merge.test.ts
import assert from "node:assert"
import { changesTo, merge, type Change } from "./merge.ts"

const apply = (s: string, cs: Change[]) => [...cs].reverse().reduce((t, c) => t.slice(0, c.from) + c.insert + t.slice(c.to), s)
const base = "First paragraph.\n\nSecond paragraph.\n\nThird paragraph."

// The writer typed at the top, the agent changed the end: both kept.
const mine = base.replace("First", "My first")
assert.equal(apply(mine, merge(base, mine, base.replace("Third paragraph.", "Third paragraph, improved."))!), "My first paragraph.\n\nSecond paragraph.\n\nThird paragraph, improved.")

// The agent changed the top, the writer typed at the end: both kept.
const mine2 = base + " More."
assert.equal(apply(mine2, merge(base, mine2, base.replace("First", "1st"))!), "1st paragraph.\n\nSecond paragraph.\n\nThird paragraph. More.")

// The agent changed the top and the end while the writer typed in between: all three kept.
const mine3 = base.replace("Second", "My second")
assert.equal(apply(mine3, merge(base, mine3, base.replace("First", "1st").replace("Third", "3rd"))!), "1st paragraph.\n\nMy second paragraph.\n\n3rd paragraph.")

// Both changed the same words: no guess, the writer decides.
assert.equal(merge(base, base.replace("Second", "2nd"), base.replace("Second paragraph", "Middle")), null)

// The changes always lead to the other text, whatever happens to lines and to the end.
let seed = 3
const rnd = (n: number) => (seed = (seed * 1103515245 + 12345) % 2147483648) % n
for (let i = 0; i < 3000; i++) {
  const make = () => Array.from({ length: rnd(7) }, () => ["", "a", "b c", "a b", "\n"][rnd(5)]).join(["\n", " "][rnd(2)])
  const [a, b] = [make(), make()]
  const cs = changesTo(a, b)
  assert.equal(apply(a, cs), b, JSON.stringify([a, b, cs]))
  for (let k = 1; k < cs.length; k++) assert.ok(cs[k].from >= cs[k - 1].to, JSON.stringify([a, b, cs]))
}
console.log("ok")
