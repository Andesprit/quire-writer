// Self-check for the reasons beside the red marks. Run: node web/why.test.ts
import assert from "node:assert"
import { kindOf, noteFor, signsOf, splitNotes } from "./why.ts"

const reply = `I fixed two things.

\`\`\`marks
{"file":"ch/one.md","was":"in","now":"leave","why":"The sentence had no verb.","kind":"Grammar"}
{"file":"ch/one.md","was":"a; b","now":"a. B","why":"Two short sentences read faster.","kind":"rm -rf <b>"}
{"file":"ch/one.md","was":"x
\`\`\``
const { text, notes } = splitNotes(reply)
assert.equal(text, "I fixed two things.")
assert.deepEqual(notes.map((n) => [n.why, n.kind]), [["The sentence had no verb.", "grammar"], ["Two short sentences read faster.", ""]])
// While it arrives nothing of the block shows, and other code blocks stay.
for (let i = reply.indexOf("```"); i <= reply.length; i++) assert.equal(splitNotes(reply.slice(0, i)).text.trim(), "I fixed two things.", `cut at ${i}`)
assert.equal(splitNotes("Run\n```sh\nls\n```\nthen `x`.").text, "Run\n```sh\nls\n```\nthen `x`.")

// A reason is shown only for the change it is about.
assert.equal(noteFor(notes, "ch/one.md", { was: "in", now: "leave" })?.kind, "grammar")
assert.equal(noteFor(notes, "ch/two.md", { was: "in", now: "leave" }), null)
assert.equal(noteFor(notes, "ch/one.md", { was: "in", now: "stay" }), null)
assert.equal(noteFor(notes, "ch/one.md", { was: "the", now: "" }), null)
assert.equal(noteFor([{ file: "one.md", was: "", now: "a whole new sentence here", why: "w", kind: "" }], "ch/one.md", { was: "", now: "new sentence" })?.why, "w")

// Two commas, two reasons: the words around each say which is which.
const commas = splitNotes('```marks\n{"was":"In winter","now":"In winter,","why":"opening","kind":"commas"}\n{"was":"finch and wren","now":"finch, and wren","why":"list","kind":"commas"}\n```').notes
const line = "In winter, the finch, and wren, stay."
const whyAt = (at: number) => noteFor(commas, "a.md", { was: "", now: ",", line, at })?.why
assert.deepEqual([9, 20, 30].map(whyAt), ["opening", "list", undefined])

// Changes of signs name themselves; changed words never count as signs.
const sign = (was: string, now: string) => signsOf({ was, now })
assert.equal(sign("birds", "birds,"), "commas")
assert.equal(sign("stay; they", "stay. They"), "semicolons")
assert.equal(sign("stay — they", "stay, they"), "dashes")
assert.equal(sign("well-known", "well known"), "hyphens")
assert.equal(sign("dont", "don’t"), "apostrophes")
assert.equal(sign("winter", "Winter"), "capital letters")
assert.equal(sign("ni\u00f1o, aqu\u00ed", "ni\u00f1o aqu\u00ed"), "commas")
assert.equal(sign("in", "leave,"), "")
assert.equal(sign("a  b", "a b"), "")
assert.equal(kindOf(notes, "ch/one.md", { was: "in", now: "leave" }), "grammar")
console.log("ok")
