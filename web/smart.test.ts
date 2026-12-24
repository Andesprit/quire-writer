// Self-check for Smart documents: side files, model answers, finding comments again.
// Run: node web/smart.test.ts
import assert from "node:assert"
import { around, locate, paragraphAt, readReply, readSmart } from "./smart.ts"

// A side file: good comments kept, broken ones dropped, defaults filled in.
const turn = { who: "voice", text: "Most?" }
assert.deepEqual(readSmart(null), { brief: "", voice: "inkling", comments: [] })
assert.deepEqual(
  readSmart({
    brief: "Be brutal",
    comments: [
      { id: "c1", quote: "most people", at: 5, thread: [turn, { who: "bot", text: "x" }] },
      { id: "c2", quote: "", thread: [turn] }, // no words to point at
      { id: "c3", quote: "a", thread: [] }, // nothing said
      "junk",
    ],
  }),
  { brief: "Be brutal", voice: "inkling", comments: [{ id: "c1", voice: "inkling", quote: "most people", at: 5, rewrite: "", thread: [turn] }] },
)

// The model's answer, with fences or chatter around it, or not an answer at all.
assert.deepEqual(readReply('```json\n{"quote": "most people", "comment": "Most?", "rewrite": ""}\n```'), { quote: "most people", comment: "Most?", rewrite: "" })
assert.deepEqual(readReply('Sure! {"quote": "a", "comment": "B", "rewrite": "a"}'), { quote: "a", comment: "B", rewrite: "" }) // same words: no rewrite
assert.equal(readReply("I cannot help with that."), null)
assert.equal(readReply('{"quote": "a", "comment": ""}'), null)
assert.equal(readReply("{broken"), null)

// Finding the words again: the copy nearest to where they were, spaces as the model wrote them.
const text = "We ship weekly.\n\nWe ship weekly, as said."
assert.deepEqual(locate(text, "ship weekly", 0), { from: 3, to: 14 })
assert.deepEqual(locate(text, "ship weekly", 20), { from: 20, to: 31 })
assert.deepEqual(locate("one\ntwo  three", "two three", 0), { from: 4, to: 14 })
assert.deepEqual(locate("a (b) c", "(b)", 0), { from: 2, to: 5 }) // not a pattern
assert.equal(locate(text, "ship daily", 0), null) // edited away: the comment is outdated
assert.equal(locate(text, "  ", 0), null)

// The paragraph around the cursor.
assert.deepEqual(paragraphAt(text, 3), { from: 0, to: 15 })
assert.deepEqual(paragraphAt(text, 15), { from: 0, to: 15 }) // at its end
assert.deepEqual(paragraphAt(text, 20), { from: 17, to: text.length })
assert.equal(paragraphAt(text, 16), null) // the blank line between
assert.equal(paragraphAt("text\n", 5), null) // the empty last line
assert.equal(paragraphAt("", 0), null)

// A long document is cut around the paragraph.
const long = "x".repeat(100)
assert.equal(around(long, 50, 200), long)
assert.equal(around(long, 50, 20), `[...]\n${"x".repeat(20)}\n[...]`)
assert.equal(around(long, 0, 20), `${"x".repeat(20)}\n[...]`)

console.log("smart: ok")
