// The editor: CodeMirror's view, which draws only the lines on screen, so a 200-page document is
// as quick to type in as a letter. It stays a normal editable text area to macOS, so the
// spellchecker and Grammarly for Mac work in it. `ta` keeps the few names of a text field the
// rest of the page uses.
import { Compartment, EditorSelection, EditorState, RangeSetBuilder, StateEffect, StateField, type Extension, type Range, type TransactionSpec } from "@codemirror/state"
import { Decoration, EditorView, GutterMarker, ViewPlugin, WidgetType, gutter, keymap, lineNumbers, placeholder, type DecorationSet, type ViewUpdate } from "@codemirror/view"
import { history, historyKeymap, redo, standardKeymap, undo } from "@codemirror/commands"
import { Prec } from "@codemirror/state"
import { sameState, startState, tokensOf, type Lang, type State } from "./highlight"
import { chunksOf, fromAgent, marksOf, placesOf, track, tracking } from "./marks"
import { $, esc, icon } from "./ui"

// ---------- syntax colors, for the lines on screen ----------

let lang: Lang = "text"
let levelOf: (line: string) => number = () => 0 // a heading's level

const mark = new Map<string, Decoration>()
const tk = (style: string) => mark.get(style) ?? (mark.set(style, Decoration.mark({ class: `tk-${style}` })), mark.get(style)!)
const line = new Map<string, Decoration>()
const ln = (cls: string) => line.get(cls) ?? (line.set(cls, Decoration.line({ class: cls })), line.get(cls)!)

const recolor = StateEffect.define<null>()

class Colors {
  decorations: DecorationSet
  states: State[] = [] // the highlighting state at the start of each line, as far as it is known
  constructor(view: EditorView) {
    this.decorations = this.draw(view)
  }
  update(u: ViewUpdate) {
    if (u.docChanged) {
      // Lines after an edit keep their state once it is what it was; an opened block goes on.
      const [a, b] = [u.startState.doc, u.state.doc]
      let [first, lastA, lastB] = [Infinity, 0, 0]
      u.changes.iterChangedRanges((fa, ta, fb, tb) => {
        first = Math.min(first, b.lineAt(fb).number)
        lastA = a.lineAt(ta).number
        lastB = b.lineAt(tb).number
        void fa
      })
      if (this.states.length >= first) {
        const st = { ...this.states[first - 1] }
        const fresh: State[] = []
        const tail = this.states.slice(lastA) // the states of the lines after the edit
        for (let n = first; n <= lastB; n++) {
          fresh.push({ ...st })
          tokensOf(b.line(n).text, st, lang)
        }
        let k = 0
        while (k < tail.length && !sameState(tail[k], st)) {
          fresh.push({ ...st })
          tokensOf(b.line(lastB + 1 + k).text, st, lang)
          k++
        }
        this.states = this.states.slice(0, first - 1).concat(fresh, tail.slice(k))
      }
    }
    const recolored = u.transactions.some((t) => t.effects.some((e) => e.is(recolor)))
    if (recolored) this.states = []
    if (recolored || u.docChanged || u.viewportChanged) this.decorations = this.draw(u.view)
  }
  stateAt(view: EditorView, n: number): State {
    if (!this.states.length) this.states.push(startState())
    for (let k = this.states.length; k < n; k++) {
      const st = { ...this.states[k - 1] }
      tokensOf(view.state.doc.line(k).text, st, lang)
      this.states.push(st)
    }
    return { ...this.states[n - 1] }
  }
  draw(view: EditorView) {
    const out = new RangeSetBuilder<Decoration>()
    for (const { from, to } of view.visibleRanges) {
      let n = view.state.doc.lineAt(from).number
      const st = this.stateAt(view, n)
      for (let at = from; at <= to; n++) {
        const l = view.state.doc.line(n)
        const raw = !!st.raw && st.raw !== "-->" && st.raw !== "*/"
        const toks = tokensOf(l.text, st, lang)
        const level = lang === "text" ? 0 : levelOf(l.text)
        if (raw || (toks[0]?.[2] === "raw" && toks[0][0] === 0 && toks[0][1] === l.length) || (/^\s*\|/.test(l.text) && lang !== "typst")) out.add(l.from, l.from, ln("ln-code"))
        else if (level && toks[0]?.[2] === "heading") out.add(l.from, l.from, ln(`ln-h${level}`))
        const lead = level && toks[0]?.[2] === "heading" ? (/^[=#]+\s/.exec(l.text)?.[0].length ?? 0) : 0
        for (const [f, t, style] of toks) {
          if (f === 0 && lead) {
            out.add(l.from, l.from + lead, tk("mark"))
            out.add(l.from + lead, l.from + t, tk(style))
          } else out.add(l.from + f, l.from + t, tk(style))
        }
        at = l.to + 1
      }
    }
    return out.finish()
  }
}
const colors = ViewPlugin.fromClass(Colors, { decorations: (v) => v.decorations })

/** The token at a position ("math", "raw", …), or "" in plain text. */
export function tokenAt(pos: number): string {
  const l = view.state.doc.lineAt(pos)
  const st = view.plugin(colors)!.stateAt(view, l.number)
  return tokensOf(l.text, st, lang).find(([f, t]) => l.from + f < pos && pos <= l.from + t)?.[2] ?? ""
}

// ---------- the red pencil: an agent's changes, marked in the text ----------

const INS = Decoration.mark({ class: "pen-in", tagName: "ins" })
class Struck extends WidgetType {
  text: string
  block: boolean
  constructor(text: string, block: boolean) {
    super()
    this.text = text
    this.block = block
  }
  eq(o: Struck) { return o.text === this.text && o.block === this.block }
  toDOM() {
    const el = document.createElement(this.block ? "div" : "del")
    el.className = `pen-out${this.block ? " block" : ""}`
    const s = this.text.replace(/\n+$/, "")
    // A chapter taken out is shown by its first and last words.
    el.innerHTML = `<span>${esc(s.length > 900 ? `${s.slice(0, 600)} … ${s.slice(-200)}` : s)}</span>`
    return el
  }
  ignoreEvent() { return false }
}

const pencil = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(deco, tr) {
    const now = tr.state.field(track)
    if (now.chunks === tr.startState.field(track).chunks) return tr.docChanged ? deco.map(tr.changes) : deco
    const out: Range<Decoration>[] = []
    const doc = tr.state.doc
    for (const c of now.chunks) {
      if (c.fromB === c.toB) {
        const at = Math.min(c.fromB, doc.length)
        out.push(Decoration.widget({ widget: new Struck(now.base!.sliceString(c.fromA, c.endA), true), block: true, side: c.fromB > doc.length ? 1 : -1 }).range(at))
        continue
      }
      for (const m of marksOf(c, now.base!, doc)) {
        if (m.removed.trim()) out.push(Decoration.widget({ widget: new Struck(m.removed, false), side: -1 }).range(m.from))
        const words = doc.sliceString(m.from, m.to) // no line under a space at either end
        const from = m.to - words.trimStart().length
        const to = m.from + words.trimEnd().length
        if (to > from) out.push(INS.range(from, to))
      }
    }
    return Decoration.set(out, true)
  },
  provide: (f) => EditorView.decorations.from(f),
})

let decide: (i: number, yes: boolean) => void
/** The yes and the no in the margin, beside each change. Screen readers and keys use the bar below. */
class Decision extends GutterMarker {
  i: number
  on: boolean
  constructor(i: number, on: boolean) {
    super()
    this.i = i
    this.on = on
  }
  eq(o: Decision) { return o.i === this.i && o.on === this.on }
  toDOM() {
    const el = document.createElement("div")
    el.className = `pen-ask${this.on ? " on" : ""}`
    for (const [yes, name, title] of [[true, "check", "Accept (Cmd+Return)"], [false, "close", "Reject (Cmd+Option+Return)"]] as const) {
      const b = document.createElement("button")
      b.type = "button"
      b.tabIndex = -1
      b.className = yes ? "pen-yes" : "pen-no"
      b.title = title
      b.innerHTML = icon(name)
      b.onmousedown = (e) => e.preventDefault() // the caret stays where it is
      b.onclick = () => decide(this.i, yes)
      el.append(b)
    }
    return el
  }
}
/** The change the caret is in or next to, else -1. */
export function chunkAt(pos: number) {
  return placesOf(view.state).findIndex((p) => p.from <= pos && pos <= p.to)
}
const margin = gutter({
  class: "pen-margin",
  side: "after",
  lineMarker(v, l) {
    const i = placesOf(v.state).findIndex((p) => !p.gone && p.from === l.from)
    return i < 0 ? null : new Decision(i, i === chunkAt(v.state.selection.main.head))
  },
  // Words taken out whole are a block of their own between the lines.
  widgetMarker(v, w, l) {
    if (!(w instanceof Struck)) return null
    const i = placesOf(v.state).findIndex((p) => p.gone && p.from === l.from)
    return i < 0 ? null : new Decision(i, i === chunkAt(v.state.selection.main.head))
  },
  lineMarkerChange: (u) => u.docChanged || u.selectionSet || chunksOf(u.startState) !== chunksOf(u.state),
})

// ---------- marks set from outside: suggestions, Smart comments, the grey autocomplete ----------

type Span = { from: number; to: number }
function spans(cls: string | ((s: any) => string)) {
  const set = StateEffect.define<Span[]>()
  const field = StateField.define<DecorationSet>({
    create: () => Decoration.none,
    update(deco, tr) {
      deco = deco.map(tr.changes)
      for (const e of tr.effects) {
        if (!e.is(set)) continue
        deco = Decoration.set(e.value.filter((s) => s.to > s.from && s.to <= tr.state.doc.length).map((s) => Decoration.mark({ class: typeof cls === "string" ? cls : cls(s) }).range(s.from, s.to)), true)
      }
      return deco
    },
    provide: (f) => EditorView.decorations.from(f),
  })
  return { field, show: (list: Span[]) => (list.length || view.state.field(field).size) && view.dispatch({ effects: set.of(list) }) }
}
const issues = spans("issue")
const smart = spans((s: { active: boolean }) => (s.active ? "smart active" : "smart"))
export const showIssues = issues.show
export const showSmart = smart.show as (list: (Span & { active: boolean })[]) => void

// What a search found in this file, and what the compiler could not read.
const found = spans((s: { now?: boolean }) => (s.now ? "found now" : "found"))
export const showFound = found.show as (list: (Span & { now?: boolean })[]) => void
const wrong = spans("wrong")
const setWrongLines = StateEffect.define<number[]>()
const wrongLines = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(deco, tr) {
    deco = deco.map(tr.changes)
    for (const e of tr.effects) if (e.is(setWrongLines)) deco = Decoration.set([...new Set(e.value)].sort((a, b) => a - b).map((at) => ln("wrong-line").range(tr.state.doc.lineAt(Math.min(at, tr.state.doc.length)).from)))
    return deco
  },
  provide: (f) => EditorView.decorations.from(f),
})
export function showWrong(list: Span[]) {
  wrong.show(list)
  if (list.length || view.state.field(wrongLines).size) view.dispatch({ effects: setWrongLines.of(list.map((s) => view.state.doc.lineAt(Math.min(s.from, view.state.doc.length)).from)) })
}

const setGhost = StateEffect.define<{ pos: number; text: string } | null>()
class Ghost extends WidgetType {
  text: string
  constructor(text: string) {
    super()
    this.text = text
  }
  eq(o: Ghost) { return o.text === this.text }
  toDOM() {
    const el = document.createElement("span")
    el.className = "ghost-text"
    el.textContent = this.text
    return el
  }
}
const ghost = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(deco, tr) {
    if (tr.docChanged) deco = Decoration.none
    for (const e of tr.effects) if (e.is(setGhost)) deco = e.value ? Decoration.set(Decoration.widget({ widget: new Ghost(e.value.text), side: 1 }).range(e.value.pos)) : Decoration.none
    return deco
  },
  provide: (f) => EditorView.decorations.from(f),
})
export function showGhost(g: { pos: number; text: string } | null) {
  if (g || view.state.field(ghost).size) view.dispatch({ effects: setGhost.of(g) })
}

// ---------- the view ----------

type Handlers = {
  edit: (u: ViewUpdate) => void
  caret: () => void
  scroll: () => void
  key: (e: KeyboardEvent) => void
  decide: (i: number, yes: boolean) => void
}
let on: Handlers
const numbers = new Compartment()
const hint = new Compartment()
const held = new Compartment()
let holding = false
let hinted = ""
let numbered = false

function extensions(): Extension {
  return [
    history(),
    tracking,
    pencil,
    colors,
    issues.field,
    smart.field,
    ghost,
    found.field,
    wrong.field,
    wrongLines,
    held.of(EditorState.readOnly.of(holding)),
    margin,
    numbers.of(numbered ? lineNumbers() : []),
    hint.of(placeholder(hinted)),
    EditorView.lineWrapping,
    EditorView.contentAttributes.of({ id: "text", spellcheck: "true", autocorrect: "on", autocapitalize: "sentences", "aria-label": "Document text" }),
    Prec.highest(
      EditorView.domEventHandlers({
        keydown: (e) => {
          on?.key(e)
          return e.defaultPrevented
        },
        // With nothing selected, Cut and Copy do nothing, as in every Mac text; the editor's own
        // way takes the whole paragraph.
        cut: (e, v) => v.state.selection.main.empty && (e.preventDefault(), true),
        copy: (e, v) => v.state.selection.main.empty && (e.preventDefault(), true),
        // macOS "smart quotes and dashes" rewrite the word before the caret after every insert, so
        // `"en")` became `“en")` and `-->` became `—>`. Markup needs the characters as written;
        // Typst and LaTeX make curly ones.
        beforeinput: (e, v) => {
          if (v.state.readOnly) return false
          // Typing over a selection: WebKit, left to change the page itself, now and then takes a
          // letter too many when the selection crosses paragraphs.
          if (e.inputType === "insertText" && e.data && !e.isComposing && !v.state.selection.main.empty) {
            e.preventDefault()
            v.dispatch(v.state.replaceSelection(e.data), { userEvent: "input.type", scrollIntoView: true })
            return true
          }
          if (e.inputType !== "insertReplacementText" || !/^[‘’“”–—]+$/.test(e.data ?? e.dataTransfer?.getData("text/plain") ?? "")) return false
          e.preventDefault()
          return true
        },
      }),
    ),
    keymap.of([...historyKeymap, ...standardKeymap]),
    EditorView.updateListener.of((u) => {
      if (!on) return
      if (u.docChanged || chunksOf(u.startState) !== chunksOf(u.state)) on.edit(u)
      if (u.selectionSet) on.caret()
    }),
  ]
}

export const view = new EditorView({ parent: $("editor"), state: EditorState.create({ extensions: extensions() }) })
view.scrollDOM.addEventListener("scroll", () => on?.scroll(), { passive: true })

export function connectView(h: Handlers) {
  on = h
  decide = h.decide
}

/** Another file: its text, its language and a fresh undo history. */
export function load(text: string, language: Lang, level: (line: string) => number) {
  lang = language
  levelOf = level
  view.setState(EditorState.create({ doc: text, extensions: extensions() }))
  view.scrollDOM.scrollTop = 0
}
/** The same text in another language (the file was renamed). */
export function setLang(language: Lang, level: (line: string) => number) {
  lang = language
  levelOf = level
  view.dispatch({ effects: recolor.of(null) })
}
export function showNumbers(yes: boolean) {
  numbered = yes
  view.dispatch({ effects: numbers.reconfigure(yes ? lineNumbers() : []) })
}

/** What an empty document says. */
export function setPlaceholder(text: string) {
  if (text === hinted) return
  hinted = text
  view.dispatch({ effects: hint.reconfigure(placeholder(text)) })
}

let cached = { doc: view.state.doc, text: "" }
export const undoTyping = () => undo(view)
export const redoTyping = () => redo(view)
/** The text position under a point of the window. */
export const posAt = (x: number, y: number) => view.posAtCoords({ x, y }, false)

export const ta = {
  /** The whole text. */
  get value() {
    if (cached.doc !== view.state.doc) cached = { doc: view.state.doc, text: view.state.doc.toString() }
    return cached.text
  },
  get selectionStart() { return view.state.selection.main.from },
  get selectionEnd() { return view.state.selection.main.to },
  setSelectionRange(from: number, to: number) {
    const max = view.state.doc.length
    view.dispatch({ selection: EditorSelection.single(Math.min(from, max), Math.min(to, max)) })
  },
  /** Typing waits while the app replaces files the open text belongs to. */
  get readOnly() { return holding },
  set readOnly(yes: boolean) {
    if (yes === holding) return
    holding = yes
    view.dispatch({ effects: held.reconfigure(EditorState.readOnly.of(yes)) })
  },
  focus(_?: FocusOptions) { view.focus() },
  get focused() { return view.dom.contains(document.activeElement) },
  contains: (n: Node | null) => !!n && view.dom.contains(n),
  addEventListener: ((type: string, f: (e: any) => void) => view.contentDOM.addEventListener(type, f)) as HTMLElement["addEventListener"],
}

/**
 * Replace a range. As typing: the caret goes after it and undo takes it back. An agent's change
 * (`agent`) leaves the caret, the scroll and the focus alone, and is marked when there is a base.
 */
export function edit(from: number, to: number, insert: string, agent = false, more: TransactionSpec = {}) {
  const text = view.state.toText(insert)
  if (agent) view.dispatch({ changes: { from, to, insert: text }, annotations: fromAgent.of(true), userEvent: "agent" }, more)
  else {
    view.focus()
    view.dispatch({ changes: { from, to, insert: text }, selection: { anchor: from + text.length }, userEvent: "input", scrollIntoView: true }, more)
  }
}

/** Bring a position into view: about a third down the page, or only if it is out of sight. */
export function reveal(pos: number, nearest = false) {
  view.dispatch({ effects: EditorView.scrollIntoView(Math.min(pos, view.state.doc.length), nearest ? { y: "nearest", yMargin: 60 } : { y: "start", yMargin: view.scrollDOM.clientHeight / 3 }) })
}

/** Where a position is on screen. */
export function coordsAt(pos: number): DOMRect {
  const r = view.coordsAtPos(Math.min(pos, view.state.doc.length))
  if (r) return new DOMRect(r.left, r.top, r.right - r.left, r.bottom - r.top)
  const box = view.scrollDOM.getBoundingClientRect() // not drawn: off screen
  const above = view.lineBlockAt(pos).top < view.scrollDOM.scrollTop
  return new DOMRect(box.left + 24, above ? box.top : box.bottom, 0, 0)
}
