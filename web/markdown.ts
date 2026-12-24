// Markdown preview: draws the text the editor sends, with math. HTML written in the text is
// shown as text, never run: a document's code must not run inside the app. A key in the editor
// draws one paragraph again, not the document, and nothing else on the page moves.
import { Parser, marked } from "marked"
import markedKatex from "marked-katex-extension"
import "katex/dist/katex.min.css"
import { Doc, type Block } from "./blocks"

const escape = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!)

marked.use(markedKatex({ throwOnError: false, nonStandard: true }), {
  renderer: { html: ({ text }) => escape(text) },
})

const page = document.getElementById("doc")!
const base = document.querySelector("base")!
const doc = new Doc()
let head = 0 // the length of the front matter, which is not shown
let text = ""

// One element for each block, in order. A long document is drawn from the top a few
// milliseconds at a time; a block not drawn yet is empty.
type Shown = HTMLElement & { block?: Block }
const shown = () => page.children as unknown as ArrayLike<Shown>

function draw(el: Shown) {
  const block = el.block
  if (!block) return
  el.block = undefined
  el.innerHTML = Parser.parse(block.tokens as Parameters<typeof Parser.parse>[0])
}

/** Change the page without moving what the writer looks at. */
function inPlace(change: () => void) {
  let ref: Element | null = null
  if (scrollY > 0) {
    ref = document.elementFromPoint(innerWidth / 2, 40)
    while (ref && ref.parentElement !== page) ref = ref.parentElement
  }
  const top = ref?.getBoundingClientRect().top ?? 0
  change()
  if (!ref?.isConnected) return
  const moved = ref.getBoundingClientRect().top - top
  if (Math.abs(moved) > 0.5) scrollBy({ top: moved, behavior: "instant" })
}

function apply(p: ReturnType<Doc["set"]>) {
  if (!p) return
  inPlace(() => {
    const all = shown()
    const next = p.added.map((block) => {
      const el = document.createElement("div") as Shown
      el.block = block
      return el
    })
    const old = Array.from({ length: p.removed }, (_, i) => all[p.at + i])
    const after = all[p.at + p.removed] ?? null
    if (next.length <= 20) next.forEach(draw)
    // A picture that is still there keeps its element: a new one would blink.
    for (const el of next.length <= 20 ? next : []) {
      for (const img of el.querySelectorAll("img")) {
        const same = old.flatMap((o) => [...o.querySelectorAll("img")]).find((o) => o.src === img.src)
        if (same) img.replaceWith(same)
      }
    }
    for (const el of old) el.remove()
    const all2 = document.createDocumentFragment()
    all2.append(...next)
    page.insertBefore(all2, after)
  })
  fill()
}

let filling = 0
let drawn = 0 // every block before this one is drawn
function fill(slice = 12) {
  clearTimeout(filling)
  const all = shown()
  const end = performance.now() + slice
  drawn = 0
  while (drawn < all.length && !all[drawn].block) drawn++
  if (drawn >= all.length) return
  inPlace(() => {
    while (drawn < all.length && performance.now() < end) draw(all[drawn++])
  })
  filling = window.setTimeout(fill, 0)
}

/** Show the paragraph the writer is in. */
function follow(caret: number) {
  const el = shown()[doc.at(Math.max(0, caret - head)).index]
  if (!el) return
  draw(el)
  const r = el.getBoundingClientRect()
  if (r.bottom > 24 && r.top < innerHeight - 24 && (r.height > innerHeight || r.bottom < innerHeight)) return
  scrollBy({ top: r.top - innerHeight / 3, behavior: "instant" })
}

const headOf = (s: string) => /^---\n[\s\S]*?\n(?:---|\.\.\.)\n/.exec(s)?.[0].length ?? 0
function set(s: string) {
  text = s
  head = headOf(s)
  apply(doc.set(s.slice(head)))
}

window.addEventListener("message", (e) => {
  if (e.source !== parent) return
  const m = e.data
  if (typeof m?.night === "string") {
    document.documentElement.toggleAttribute("data-night", !!m.night)
    document.documentElement.style.setProperty("--page", m.night)
  }
  if (typeof m?.markdown === "string") {
    // Images are relative to the file's folder.
    const href = `/file/${m.dir ? `${m.dir.split("/").map(encodeURIComponent).join("/")}/` : ""}`
    if (base.getAttribute("href") !== href) {
      base.href = href
      set("")
      scrollTo(0, 0)
    }
    set(m.markdown)
  } else if (m?.edits) {
    // Positions are in the text before any of them: from the last one back, they stay right.
    for (const [from, to, insert] of [...m.edits].reverse()) {
      const next = text.slice(0, from) + insert + text.slice(to)
      if (from < head || headOf(next) !== head) set(next)
      else {
        text = next
        apply(doc.edit(from - head, to - head, insert))
      }
    }
    if (text.length !== m.length) return parent.postMessage("ready", "*") // a message was missed: ask for it all
  }
  if (typeof m?.caret === "number" && m.caret > 0) follow(m.caret)
})

// A click shows that place in the text. Links stay in the editor's preview: no page may
// replace this one.
document.addEventListener("click", (e) => {
  if ((e.target as Element).closest("a")) return e.preventDefault()
  if (getSelection()?.toString()) return
  let el = e.target as HTMLElement | null
  while (el && el.parentElement !== page) el = el.parentElement
  if (!el) return
  const index = [...page.children].indexOf(el)
  const start = doc.startOf(index)
  const raw = doc.blocks[index].raw
  const at = document.caretRangeFromPoint(e.clientX, e.clientY)
  const words = at?.startContainer.textContent?.slice(Math.max(0, at.startOffset - 16), at.startOffset) ?? ""
  const found = words.trim() ? raw.indexOf(words) : -1
  parent.postMessage({ jump: head + start + (found < 0 ? 0 : found + words.length) }, "*")
})

parent.postMessage("ready", "*")
