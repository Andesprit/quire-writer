// The Comments pane of a Smart document: the brief, the voice, and the comments in document
// order, each on the words it is about. The comments live in the document's side file.
import { $, esc, icon, toast } from "./ui"
import { BRIEFS, VOICES, around, locate, paragraphAt, readReply, readSmart, threadText, voicePrompt, type Comment, type Smart, type Voice } from "./smart"

// What the pane needs from the editor. main.ts connects it at start.
type Host = {
  send: (msg: object) => void
  req: () => number // a request number shared with the rest of the page
  path: () => string | null
  text: () => string
  caret: () => number
  replace: (from: number, to: number, text: string) => void // as typing would, so undo works
  reveal: (from: number, to: number) => void
  paint: (marks: { from: number; to: number; active: boolean }[]) => void
  model: () => object // the Edits model, or {} for the agent
  problem: () => string // why the Edits model cannot be asked now, or ""
  showComments: (show: boolean) => void // the pane's tab is there only for a Smart document
}
let host: Host
export function connectSmart(h: Host) {
  host = h
}

const store = {
  get: (k: string) => { try { return localStorage.getItem(k) } catch { return null } },
  set: (k: string, v: string) => { try { localStorage.setItem(k, v) } catch {} },
}

let doc: Smart | null = null // the open file's, or null when it is not a Smart document
let found = new Map<string, { from: number; to: number }>() // each comment's words, where they are now
let active = "" // the comment under the cursor
type Wait = { voice: string; at: number; reply?: string } // a new comment, or a reply to `reply`
const waiting = new Map<number, Wait>()
let saveTimer = 0
let shown = "" // the list's HTML: drawn again only when it changes

const list = $("sm-list")
const brief = $<HTMLTextAreaElement>("sm-brief")
const voiceSel = $<HTMLSelectElement>("sm-voice")

// ---------- voices: the five built in, and the writer's own (kept for every document) ----------

const ownVoices = (): Voice[] => {
  try {
    const v = JSON.parse(store.get("smart.voices") ?? "[]")
    return Array.isArray(v) ? v.filter((x) => x && typeof x.id === "string" && typeof x.name === "string" && typeof x.style === "string") : []
  } catch {
    return []
  }
}
const voices = () => [...VOICES, ...ownVoices()]
const voiceOf = (id: string) => voices().find((v) => v.id === id) ?? VOICES[0]
const COLORS = ["#5c66c4", "#3f8a6a", "#b5584f", "#a2782c", "#4c78b0", "#4f8b86", "#8a5fa8", "#b0617f"]
function colorOf(id: string) {
  const i = VOICES.findIndex((v) => v.id === id)
  if (i >= 0) return COLORS[i]
  let h = 0
  for (const c of id) h = (h * 31 + c.charCodeAt(0)) >>> 0
  return COLORS[5 + (h % 3)]
}
const avatar = (v: Voice) => `<span class="sm-avatar" style="--av: ${colorOf(v.id)}" aria-hidden="true">${esc(v.name.trim()[0]?.toUpperCase() ?? "?")}</span>`

function renderVoices() {
  voiceSel.innerHTML = voices().map((v) => `<option value="${esc(v.id)}">${esc(v.name)}</option>`).join("")
  voiceSel.value = doc ? voiceOf(doc.voice).id : "inkling"
}

// ---------- opening, saving ----------

/** A file was opened: `data` is its side file, null for a document that is not Smart. */
export function openSmart(data: unknown) {
  flush() // the last change to the file before goes to its own side file
  waiting.clear()
  doc = data == null ? null : readSmart(data)
  active = ""
  host.showComments(!!doc)
  if (!doc) return host.paint([])
  brief.value = doc.brief
  fitBrief()
  renderVoices()
  refresh()
}

let unsaved: Smart | null = null
function save() {
  clearTimeout(saveTimer)
  unsaved = doc
  saveTimer = window.setTimeout(flush, 500)
}
/** The last change goes to the side file now: before the app quits or another folder opens. */
export { flush as flushSmart }
function flush() {
  clearTimeout(saveTimer)
  const path = host.path()
  if (unsaved && path) host.send({ type: "smart_save", path, data: unsaved })
  unsaved = null
}

// ---------- the comments and their words ----------

/** The text changed or the cursor moved: find each comment's words again and paint them. */
export function refresh() {
  if (!doc) return
  const text = host.text()
  found = new Map()
  for (const c of doc.comments) {
    const at = locate(text, c.quote, c.at)
    if (at) {
      found.set(c.id, at)
      c.at = at.from // nearer next time; saved with the next change
    }
  }
  doc.comments.sort((a, b) => a.at - b.at)
  onCaret(true)
  render()
}

/** The comment whose words hold the cursor is the active one. */
export function onCaret(quiet = false) {
  if (!doc) return
  const pos = host.caret()
  const under = doc.comments.find((c) => {
    const f = found.get(c.id)
    return f && f.from <= pos && pos <= f.to
  })
  const next = under?.id ?? (quiet ? active : "")
  if (next !== active) {
    active = next
    if (!quiet) render()
    if (active) list.querySelector(`[data-id="${active}"]`)?.scrollIntoView({ block: "nearest" })
  }
  paint()
}

function paint() {
  host.paint([...found].map(([id, f]) => ({ ...f, active: id === active })))
}

function render() {
  if (!doc) return
  const cards = doc.comments.map(card)
  for (const [req, w] of waiting) {
    if (w.reply) continue // shown in its comment
    const v = voiceOf(w.voice)
    cards.push(`<div class="sm-card pending" data-req="${req}"><div class="sm-head">${avatar(v)}<span class="sm-name">${esc(v.name)}</span></div><p class="sm-text muted">${icon("loading", "codicon-modifier-spin")} Reading the paragraph…</p></div>`)
  }
  // A reply being typed survives the redraw, focus and all.
  const drafts = new Map([...list.querySelectorAll<HTMLTextAreaElement>(".sm-reply")].map((t) => [t.closest<HTMLElement>(".sm-card")!.dataset.id, t.value]))
  const focused = (document.activeElement as HTMLElement | null)?.closest<HTMLElement>(".sm-card")?.dataset.id
  const html = cards.join("")
  if (html !== shown) {
    list.innerHTML = shown = html
    for (const t of list.querySelectorAll<HTMLTextAreaElement>(".sm-reply")) {
      const id = t.closest<HTMLElement>(".sm-card")!.dataset.id
      t.value = drafts.get(id) ?? ""
      if (t.value) fit(t)
      if (id === focused) t.focus({ preventScroll: true })
    }
  }
  $("sm-empty").hidden = cards.length > 0
  paint()
}

function card(c: Comment): string {
  const v = voiceOf(c.voice)
  const gone = !found.has(c.id)
  const replying = [...waiting.values()].some((w) => w.reply === c.id)
  const turns = c.thread
    .map((t, i) => (i === 0 ? `<p class="sm-text">${esc(t.text)}</p>` : `<p class="sm-text ${t.who}"><span class="sm-who">${t.who === "voice" ? esc(v.name) : "You"}</span> ${esc(t.text)}</p>`))
    .join("")
  const rewrite =
    c.rewrite && !gone
      ? `<div class="sm-rewrite"><del>${esc(c.quote)}</del> <ins>${esc(c.rewrite)}</ins></div>
         <div class="sm-actions"><button class="btn primary sm" data-act="accept">${icon("check")} Accept</button><button class="btn secondary sm" data-act="discard">Discard</button></div>`
      : ""
  return `<div class="sm-card${c.id === active ? " active" : ""}${gone ? " gone" : ""}" data-id="${esc(c.id)}" tabindex="0">
    <div class="sm-head">${avatar(v)}<span class="sm-name">${esc(v.name)}</span>
      <button class="icon-btn small" data-act="resolve" title="Resolve">${icon("check")}</button></div>
    ${gone ? `<p class="sm-quote">Outdated: "${esc(c.quote)}" is no longer in the text.</p>` : ""}
    ${turns}${rewrite}
    ${replying ? `<p class="sm-text muted">${icon("loading", "codicon-modifier-spin")} Thinking…</p>` : ""}
    <textarea class="sm-reply" rows="1" placeholder="Reply" aria-label="Reply to ${esc(v.name)}"${replying ? " disabled" : ""}></textarea>
  </div>`
}

// ---------- asking ----------

/** Ask the chosen voice about the paragraph at the cursor. The first question makes a Markdown
    file a Smart document; its side file is written when the first comment comes. */
export function askHere() {
  if (!doc && host.path()?.endsWith(".md")) openSmart({})
  if (!doc) return
  const why = host.problem()
  if (why) return toast(`Comments use the Edits model. ${why}`)
  const text = host.text()
  const para = paragraphAt(text, host.caret())
  if (!para) return toast("Put the cursor in a paragraph with text, then ask.", "info")
  $("comments-tab").click() // the answer comes there
  const req = host.req()
  waiting.set(req, { voice: voiceSel.value, at: para.from })
  ask(req, voiceOf(voiceSel.value), text.slice(para.from, para.to), para.from, "")
  render()
}

function ask(req: number, v: Voice, paragraph: string, at: number, thread: string) {
  host.send({
    type: "comment",
    req,
    path: host.path(),
    voice: voicePrompt(v),
    brief: doc?.brief ?? "",
    document: around(host.text(), at),
    paragraph,
    thread,
    ...host.model(),
  })
}

/** The model answered: a new comment, or the voice's reply in a comment's thread. */
export function onComment(req: number, reply: string) {
  const w = waiting.get(req)
  if (!w || !doc) return
  waiting.delete(req)
  const r = readReply(reply)
  if (!r) {
    render()
    return toast("The model did not answer with a comment. Ask again, or choose another model in the Edits settings.")
  }
  if (w.reply) {
    const c = doc.comments.find((c) => c.id === w.reply)
    if (c) {
      c.thread.push({ who: "voice", text: r.comment })
      if (r.rewrite) c.rewrite = r.rewrite
    }
  } else {
    const text = host.text()
    const para = paragraphAt(text, w.at) ?? { from: w.at, to: w.at }
    // Its words, or the start of the paragraph when the model did not copy them exactly.
    let at = r.quote ? locate(text, r.quote, para.from) : null
    if (!at || at.from < para.from || at.to > para.to) {
      const start = text.slice(para.from, para.to).replace(/\s+$/, "")
      const cut = start.length > 80 ? start.slice(0, start.lastIndexOf(" ", 80) > 20 ? start.lastIndexOf(" ", 80) : 80) : start
      at = { from: para.from, to: para.from + cut.length }
    }
    const quote = text.slice(at.from, at.to)
    const id = `c${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`
    doc.comments.push({ id, voice: w.voice, quote, at: at.from, rewrite: r.quote && quote === r.quote ? r.rewrite : "", thread: [{ who: "voice", text: r.comment }] })
    active = id
  }
  save()
  refresh()
}

/** The request failed: say why where the writer asked. */
export function onCommentError(req: number, message: string): boolean {
  if (!waiting.delete(req)) return false
  render()
  toast(message)
  return true
}

// ---------- the pane's controls ----------

list.addEventListener("click", (e) => {
  const t = e.target as HTMLElement
  const el = t.closest<HTMLElement>(".sm-card[data-id]")
  const c = el && doc?.comments.find((c) => c.id === el.dataset.id)
  if (!c || !doc) return
  const act = t.closest<HTMLElement>("[data-act]")?.dataset.act
  const at = found.get(c.id)
  if (act === "resolve") {
    const d = doc
    const i = d.comments.indexOf(c)
    d.comments.splice(i, 1)
    save()
    refresh()
    toast("Comment resolved.", "info", [{ label: "Undo", run: () => { if (doc === d) { d.comments.splice(i, 0, c); save(); refresh() } } }])
  } else if (act === "accept" && at) {
    host.replace(at.from, at.to, c.rewrite)
    c.quote = c.rewrite
    c.rewrite = ""
    save()
    refresh()
  } else if (act === "discard") {
    c.rewrite = ""
    save()
    render()
  } else if (!t.closest("textarea") && at) {
    active = c.id
    host.reveal(at.from, at.to)
    render()
  }
})

list.addEventListener("keydown", (e) => {
  const t = e.target as HTMLElement
  if (!t.matches(".sm-reply") || e.key !== "Enter" || e.shiftKey || e.isComposing) return
  e.preventDefault()
  const ta = t as HTMLTextAreaElement
  const id = t.closest<HTMLElement>(".sm-card")?.dataset.id
  const c = doc?.comments.find((c) => c.id === id)
  const said = ta.value.trim()
  if (!c || !said) return
  const why = host.problem()
  if (why) return toast(`Comments use the Edits model. ${why}`)
  c.thread.push({ who: "writer", text: said })
  const text = host.text()
  const at = found.get(c.id)?.from ?? c.at
  const para = paragraphAt(text, at) ?? { from: at, to: at + c.quote.length }
  const req = host.req()
  waiting.set(req, { voice: c.voice, at, reply: c.id })
  ask(req, voiceOf(c.voice), text.slice(para.from, para.to), at, threadText(c))
  ta.value = ""
  save()
  render()
})

list.addEventListener("input", (e) => {
  const t = e.target as HTMLTextAreaElement
  if (t.matches(".sm-reply")) fit(t)
})

const fit = (t: HTMLTextAreaElement) => {
  t.style.height = "auto"
  t.style.height = `${t.scrollHeight + 2}px`
}
const fitBrief = () => fit(brief)

brief.oninput = () => {
  fitBrief()
  if (!doc) return
  doc.brief = brief.value
  renderChips()
  save()
}

const chips = $("sm-chips")
function renderChips() {
  chips.innerHTML = BRIEFS.map((b) => `<button type="button" class="sm-chip" aria-pressed="${brief.value.includes(b)}">${esc(b)}</button>`).join("")
}
chips.onmousedown = (e) => e.preventDefault() // keep the brief focused, so the chips stay
chips.onclick = (e) => {
  const b = (e.target as HTMLElement).closest("button")
  if (!b || !doc) return
  const said = b.textContent ?? ""
  brief.value = brief.value.includes(said) ? brief.value.replace(said, "").replace(/\s*\.\s*\./g, ".").replace(/^[\s.]+|\s+$/g, "") : `${brief.value.replace(/[\s.]*$/, "")}${brief.value.trim() ? ". " : ""}${said}.`
  brief.dispatchEvent(new Event("input"))
}
renderChips()

voiceSel.onchange = () => {
  if (!doc) return
  doc.voice = voiceSel.value
  save()
}
$("sm-ask").onclick = askHere

// ---------- Manage voices ----------

const vd = $<HTMLDialogElement>("voices-ask")
function renderVoiceList() {
  $("voice-list").innerHTML = voices()
    .map((v) => `<li>${avatar(v)}<div><b>${esc(v.name)}</b><p class="muted">${esc(v.style)}</p></div>${VOICES.includes(v) ? "" : `<button type="button" class="btn ghost sm" data-del="${esc(v.id)}">Remove</button>`}</li>`)
    .join("")
}
$("sm-voices").onclick = () => {
  renderVoiceList()
  vd.showModal()
}
$("voice-list").onclick = (e) => {
  const id = (e.target as HTMLElement).closest<HTMLElement>("[data-del]")?.dataset.del
  if (!id) return
  store.set("smart.voices", JSON.stringify(ownVoices().filter((v) => v.id !== id)))
  renderVoiceList()
  renderVoices()
}
$("voice-add").onclick = () => {
  const name = $<HTMLInputElement>("voice-name")
  const style = $<HTMLTextAreaElement>("voice-style")
  if (!name.value.trim() || !style.value.trim()) return toast("Give the voice a name and say how it reads.", "info")
  const v = { id: `v${Date.now().toString(36)}`, name: name.value.trim(), style: style.value.trim() }
  store.set("smart.voices", JSON.stringify([...ownVoices(), v]))
  name.value = style.value = ""
  renderVoiceList()
  renderVoices()
}
