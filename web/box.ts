// One box for everything: files, headings and commands, found by typing a few letters. The same
// list, held to what can be inserted, opens where the writer types "/" on an empty line.
import { matched, search, type Item } from "./search"
import { $, esc, icon } from "./ui"

const keycaps = (keys = "") => (keys ? `<span class="keys">${esc(keys)}</span>` : "")

/** A label with the letters that were typed marked in it. */
function shown(label: string, query: string) {
  let [html, at] = ["", 0]
  for (const [from, to] of matched(label, query)) {
    if (from < at) continue
    html += `${esc(label.slice(at, from))}<mark>${esc(label.slice(from, to))}</mark>`
    at = to
  }
  return html + esc(label.slice(at))
}

/** Draw a list of items as options of `list`; returns how to move and pick. */
function menu(list: HTMLElement, done: () => void) {
  let items: Item[] = []
  let on = 0
  const paint = () => {
    for (const [i, el] of [...list.querySelectorAll<HTMLElement>("[role=option]")].entries()) {
      el.setAttribute("aria-selected", String(i === on))
      if (i === on) el.scrollIntoView({ block: "nearest" })
    }
  }
  const pick = (i = on) => {
    const it = items[i]
    if (!it) return
    done()
    it.run()
  }
  list.onmousedown = (e) => e.preventDefault() // the typing place keeps the keyboard
  list.onclick = (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[role=option]")
    if (el) pick(Number(el.dataset.i))
  }
  return {
    pick,
    show(next: Item[], none: string, query = "", start = 0) {
      items = next
      on = Math.max(0, Math.min(start, next.length - 1))
      let group = ""
      list.innerHTML = items.length
        ? items
            .map((it, i) => {
              const head = it.group !== group ? `<div class="pal-group" role="presentation">${esc((group = it.group))}</div>` : ""
              return `${head}<div role="option" id="${list.id}-${i}" data-i="${i}"${it.indent ? ` style="padding-left:${12 + it.indent * 16}px"` : ""}>${icon(it.icon)}<span class="name">${shown(it.label, query)}</span>${it.hint ? `<span class="hint">${esc(it.hint)}</span>` : ""}${keycaps(it.keys)}</div>`
            })
            .join("")
        : `<p class="muted pal-none">${esc(none)}</p>`
      paint()
    },
    move(step: number) {
      if (items.length) on = (on + step + items.length) % items.length
      paint()
    },
    get active() { return items.length ? `${list.id}-${on}` : "" },
    get size() { return items.length },
  }
}

const box = $<HTMLDialogElement>("palette")
const input = $<HTMLInputElement>("palette-input")
export type Found = { items: Item[]; query: string; none: string; at?: number }
/** What the box is for now: its question, and the answers to what is typed. */
type Finder = { ask: string; help?: string; find: (typed: string) => Found }
let finder: Finder
const list = menu($("palette-list"), () => box.close())
const refresh = () => {
  const got = finder.find(input.value)
  list.show(got.items, got.none, got.query, got.at)
  input.setAttribute("aria-activedescendant", list.active)
}
export function openPalette(next: Finder, start = "") {
  finder = next
  input.placeholder = next.ask
  input.setAttribute("aria-label", next.ask)
  $("palette-help").hidden = !next.help
  $("palette-help").textContent = next.help ?? ""
  input.value = start
  // Over the text, not over the preview: a native view, which would have to hide.
  const preview = document.getElementById("preview")!.getBoundingClientRect()
  const left = preview.width ? preview.left - 572 : -1
  box.style.marginLeft = left >= 12 && left < (innerWidth - 560) / 2 ? `${left}px` : ""
  if (!box.open) box.showModal()
  $("palette-list").scrollTop = 0
  refresh()
}
input.oninput = refresh
input.onkeydown = (e) => {
  if (e.key === "ArrowDown" || e.key === "ArrowUp") list.move(e.key === "ArrowDown" ? 1 : -1)
  else if (e.key === "Enter" && !e.isComposing) list.pick()
  else return
  e.preventDefault()
  input.setAttribute("aria-activedescendant", list.active)
}
box.onclick = (e) => e.target === box && box.close() // outside the box

// ---------- "/" in the text ----------

const slash = $("slash")
const slashList = menu(slash, () => closeSlash())
export const slashOpen = () => !slash.hidden
export function closeSlash() {
  slash.hidden = true
}
/** Show what `/query` can insert; closes itself when nothing fits. */
export function showSlash(items: Item[], query: string) {
  const got = search(items, query, 40)
  if (!got.length) return closeSlash()
  slashList.show(got, "")
  slash.hidden = false
}
/** True when the menu used the key. */
export function slashKey(e: KeyboardEvent): boolean {
  if (slash.hidden) return false
  if (e.key === "ArrowDown" || e.key === "ArrowUp") slashList.move(e.key === "ArrowDown" ? 1 : -1)
  else if (e.key === "Enter" || e.key === "Tab") slashList.pick()
  else if (e.key === "Escape") closeSlash()
  else return false
  return true
}
