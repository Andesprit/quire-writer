// The page edges: a document lies open as a book does, the pages before this one stacked on the
// left and those to come on the right. They show how long it is, where the writer is and, in
// red, where an agent changed something. A click on an edge opens the document there.
import { MOST, edgesOf } from "./pages"
import { $ } from "./ui"

let shown = ""
let go: (pos: number) => void
let nameOf: (from: number, to: number) => string
export function connectEdges(open: typeof go, title: typeof nameOf) {
  go = open
  nameOf = title
}

export function drawEdges(length: number, pos: number, marks: readonly number[]) {
  const most = innerWidth < 640 ? 4 : MOST
  const { left, right } = edgesOf(length, pos, marks, most)
  const key = JSON.stringify([left, right])
  if (key === shown) return
  shown = key
  for (const [id, edges] of [["edges-left", left], ["edges-right", right]] as const) {
    $(id).replaceChildren(
      ...edges.map((e, i) => {
        const el = document.createElement("i")
        el.className = e.red ? "red" : ""
        el.style.setProperty("--i", String(i))
        el.dataset.from = String(e.from)
        el.dataset.to = String(e.to)
        return el
      }),
    )
  }
}
for (const id of ["edges-left", "edges-right"]) {
  const el = $(id)
  // The pages' names are looked up when the pointer asks, not on every key.
  el.onpointerover = (e) => {
    const t = e.target as HTMLElement
    if (t.dataset.from) t.title = nameOf(Number(t.dataset.from), Number(t.dataset.to))
  }
  el.onclick = (e) => {
    const t = e.target as HTMLElement
    if (t.dataset.from) go(Number(t.dataset.from))
  }
}
