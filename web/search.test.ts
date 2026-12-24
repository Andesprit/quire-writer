// Self-check for finding commands. Run: node web/search.test.ts
import assert from "node:assert"
import { matched, search } from "./search.ts"

const names = ["Bold", "Table", "Export as PDF", "Show the preview", "chapters/intro.typ", "Label", "Numbered list"]
const items = names.map((label) => ({ label, group: "", icon: "", run() {} }))
const first = (q: string) => search(items, q)[0]?.label
assert.equal(first("tab"), "Table")
assert.equal(first("pdf"), "Export as PDF")
assert.equal(first("ex pdf"), "Export as PDF")
assert.equal(first("intro"), "chapters/intro.typ")
assert.equal(first("nlist"), "Numbered list")
assert.equal(first("zzz"), undefined)
assert.equal(search(items, "").length, names.length)

// Files, in the order the writer used them last.
const files = ["chapter/text.typ", "latex/main.tex", "context.typ", "tex/appendix.typ", "main.typ"].map((label) => ({ label, group: "", icon: "", run() {} }))
const file = (q: string) => search(files, q)[0]?.label
assert.equal(file("tex"), "latex/main.tex", "an extension finds its files first")
assert.equal(file("txt"), "chapter/text.typ")
assert.equal(file("ltx/m"), "latex/main.tex", "letters across folders")
assert.equal(file("TEX"), file("tex"))
assert.equal(file("absent"), undefined)
assert.equal(search([{ ...files[0], label: "dir/abc.typ" }, { ...files[0], label: "abc.typ" }], "abc")[0].label, "abc.typ")
assert.deepEqual(matched("Preview as Word", "prev"), [[0, 4]])
assert.deepEqual(matched("Export as PDF", "ex pdf"), [[0, 2], [10, 13]])
assert.deepEqual(matched("abc", "acb"), [], "letters in order only")
console.log("search: ok")
