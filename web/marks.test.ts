// Self-check for the red pencil. Run: node web/marks.test.ts
import assert from "node:assert"
import { EditorState, Text } from "@codemirror/state"
import { Chunk } from "@codemirror/merge"
import { history, redo, undo } from "@codemirror/commands"
import { accept, baseOf, chunksOf, fromAgent, marksOf, placesOf, reject, setBase, settle, tracking } from "./marks.ts"

const T = (s: string) => Text.of(s.split("\n"))
const base = "One bird sat in the tree.\n\nTwo birds flew over the lake.\n\nThree birds slept."
const agent = base.replace("sat in", "waited in").replace("Three birds slept.", "Three birds slept until noon.")
let s = EditorState.create({ doc: base, extensions: [history(), tracking] })
const run = (spec: any) => (s = s.update(spec).state)
const cmd = (c: typeof undo) => c({ state: s, dispatch: (tr) => (s = tr.state) })
const text = () => s.doc.toString()
const before = () => baseOf(s)?.toString() ?? null
const spans = (c: readonly Chunk[]) => c.map((x) => [x.fromA, x.toA, x.fromB, x.toB])
const sound = () => before() == null || assert.deepEqual(spans(chunksOf(s)), spans(Chunk.build(baseOf(s)!, s.doc)))
const type = (from: number, to: number, insert: string) => run({ changes: { from, to, insert }, userEvent: "input.type" })
const land = () => run({ changes: { from: 0, to: s.doc.length, insert: agent }, effects: setBase.of({ base: T(base) }), annotations: fromAgent.of(true) })

// The agent's changes are marked; one undo takes them all back.
land()
assert.equal(chunksOf(s).length, 2)
cmd(undo)
assert.equal(text(), base)
assert.equal(before(), null)
cmd(redo)
assert.equal(text(), agent)
assert.equal(chunksOf(s).length, 2)

// What the writer types next to the marks is not marked: other line, same line, on both sides.
type(text().indexOf("Two birds"), text().indexOf("Two birds") + 3, "Four")
assert.equal(chunksOf(s).length, 2)
sound()
type(3, 3, " small")
sound()
type(text().indexOf(" the tree"), text().indexOf(" the tree"), " all day in")
sound()
assert.equal(chunksOf(s).length, 2)
assert.deepEqual(marksOf(chunksOf(s)[0], baseOf(s)!, s.doc).map((m) => [text().slice(m.from, m.to), m.removed]), [["waited", "sat"]])
assert.ok(before()!.startsWith("One small bird sat in all day in the tree.\n\nFour birds"))

// Reject gives the old words back and keeps the writer's; accept keeps the new ones.
const kept = text()
run(reject(s, 0)!)
assert.ok(text().startsWith("One small bird sat in all day in the tree."))
assert.equal(chunksOf(s).length, 1)
sound()
cmd(undo)
assert.equal(text(), kept)
assert.equal(chunksOf(s).length, 2)
run(accept(s, 0)!)
assert.equal(text(), kept)
assert.equal(chunksOf(s).length, 1)
sound()
run(accept(s, 0)!)
assert.equal(before(), null)

// Undo brings the decisions back, one by one, then the writer's words, then the agent's.
cmd(undo)
assert.equal(chunksOf(s).length, 1)
cmd(undo)
assert.equal(chunksOf(s).length, 2)
assert.equal(text(), kept)
sound()
for (let i = 0; i < 10; i++) cmd(undo)
assert.equal(text(), base)
assert.equal(before(), null)
for (let i = 0; i < 10; i++) cmd(redo)
assert.equal(text(), kept)
assert.equal(before(), null)

// A long random session: the marks always equal a fresh comparison, and undo returns to the start.
let seed = 7
const rnd = (n: number) => (seed = (seed * 1103515245 + 12345) % 2147483648) % n
for (let round = 0; round < 40; round++) {
  s = EditorState.create({ doc: base, extensions: [history(), tracking] })
  land()
  for (let i = 0; i < 25; i++) {
    const from = rnd(s.doc.length + 1)
    const n = chunksOf(s).length
    const act = rnd(10)
    if (act === 0 && n) run(accept(s, rnd(placesOf(s).length))!)
    else if (act === 1 && n) run(reject(s, rnd(placesOf(s).length))!)
    else if (act === 2) cmd(undo)
    else if (act === 3) cmd(redo)
    else type(from, Math.min(s.doc.length, from + rnd(4)), ["x", "", " y", "\n", "zz\n"][rnd(5)])
    if (before() != null) {
      // Applied in full, the marks turn the base into the text.
      let out = ""
      let at = 0
      const [a, b] = [before()!, text()]
      for (const c of chunksOf(s)) {
        assert.equal(a.slice(at, c.fromA), b.slice(out.length, c.fromB))
        out += a.slice(at, c.fromA) + b.slice(c.fromB, c.toB)
        at = c.toA
      }
      assert.equal(out + a.slice(at), b)
    }
  }
  for (let i = 0; i < 60; i++) cmd(undo)
  assert.equal(text(), base)
  assert.equal(before(), null)
}

// Some marks decided and the rest left, in any order: nothing else moves, and it is one undo.
const marks = () => chunksOf(s).flatMap((c) => marksOf(c, baseOf(s)!, s.doc))
const words = ["One", "bird,", "sat;", "in", "\u00e1rbol", "\ud83c\udf32", "the", "tree."]
for (let round = 0; round < 300; round++) {
  const lines = (n: number) => Array.from({ length: n }, () => Array.from({ length: rnd(12) }, () => words[rnd(8)]).join(" "))
  const old = lines(6)
  const now = old.flatMap((l) => (rnd(8) ? [l.replace(words[rnd(8)], words[rnd(8)]).replace(words[rnd(8)], "")] : rnd(2) ? [] : [l, ...lines(1)]))
  s = EditorState.create({ doc: old.join("\n"), extensions: [history(), tracking] })
  run({ changes: { from: 0, to: s.doc.length, insert: now.join("\n") }, effects: setBase.of({ base: T(old.join("\n")) }), annotations: fromAgent.of(true) })
  const [o, n] = [old.join("\n"), now.join("\n")]
  if (o === n) continue
  const all = marks()
  const some = all.filter(() => rnd(2))
  const left = all.length - some.length
  for (const yes of [true, false]) {
    if (some.length) run(settle(s, some, yes)!)
    if (left) {
      if (yes) assert.equal(text(), n)
      else assert.equal(before(), o)
      run(settle(s, marks(), !yes)!)
    }
    // The first kind one way and the rest the other: together the base and the text agree.
    assert.equal(before() ?? text(), text())
    if (!left) assert.equal(text(), yes ? n : o)
    if (!some.length) assert.equal(text(), yes ? o : n)
    for (let i = 0; i < 2; i++) if (before() !== o || text() !== n) cmd(undo)
    assert.equal(text(), n)
    assert.equal(before(), o)
  }
}

// Paragraphs that all changed are decided one by one, though the comparison joins them.
s = EditorState.create({ doc: "one a\n\ntwo b\n\nthree c\n\nfour", extensions: [history(), tracking] })
run({ changes: { from: 0, to: s.doc.length, insert: "one A\n\ntwo B\n\nthree C and C\n\nfour" }, effects: setBase.of({ base: s.doc }), annotations: fromAgent.of(true) })
assert.equal(chunksOf(s).length, 1)
assert.deepEqual(placesOf(s).map((p) => [text().slice(p.from, p.to), p.marks.length]), [["one A", 1], ["two B", 1], ["three C and C", 1]])
run(reject(s, 1)!)
assert.equal(text(), "one A\n\ntwo b\n\nthree C and C\n\nfour")
assert.equal(before(), "one a\n\ntwo b\n\nthree c\n\nfour")

// Close edits are one mark, far ones are not.
const near = [T("the cat is on a mat and the dog sleeps by the fire"), T("the dog in on a mat and the dog rests by the fire")]
assert.equal(marksOf(Chunk.build(near[0], near[1])[0], near[0], near[1]).length, 2)
// Whole words are marked, never a part of one; a new word beside an old one leaves it alone.
const said = (a: string, b: string) => marksOf(Chunk.build(T(a), T(b))[0], T(a), T(b)).map((m) => [b.slice(m.from, m.to).trim(), m.removed.trim()])
assert.deepEqual(said("it compares the values here", "it sets the values here"), [["sets", "compares"]])
assert.deepEqual(said("one bird sat", "one birds sat"), [["birds", "bird"]])
assert.deepEqual(said("the values with it", "the values beside with it"), [["beside", ""]])
assert.deepEqual(said("the \u00e1rbol falls", "the \u00e1rboles falls"), [["\u00e1rboles", "\u00e1rbol"]])
console.log("ok")
