// The red pencil: an agent's changes shown as marks in the text, each accepted or rejected on
// its own. `base` is the text before the unreviewed changes; it lives in the editor's state, so
// undo brings back a decision as it brings back typing. Only what an agent (or another
// program) changed is marked: what the writer types goes into the base too.
import { Annotation, ChangeSet, EditorState, StateEffect, StateField, Text, type Extension, type Transaction } from "@codemirror/state"
import { invertedEffects } from "@codemirror/commands"
import { Chunk } from "@codemirror/merge"

/** Marks a change as an agent's: it is shown to the writer instead of joining the base. */
export const fromAgent = Annotation.define<boolean>()
/** A new base, and how it changed when that is known: then only that place is compared again. */
export const setBase = StateEffect.define<{ base: Text | null; change?: ChangeSet }>()

// Time limits, after which the diff turns quicker and rougher. Without one, an agent's rewrite of
// a long chapter froze the page for minutes. Typing gets the short one: it waits for each key.
const FIRST = { timeout: 100 }
const TYPING = { timeout: 10 }

type Track = { base: Text | null; chunks: readonly Chunk[]; undo?: ChangeSet }
const NONE: Track = { base: null, chunks: [] }

/** Where a stretch of the text is in the base, or null when it touches an agent's words. */
export function toBase(chunks: readonly Chunk[], from: number, to: number): { from: number; to: number } | null {
  let shift = 0 // base position minus text position
  for (const c of chunks) {
    if (to < c.fromB) break
    if (from >= c.toB) {
      shift = c.toA - c.toB
      continue
    }
    if (from < c.fromB || to > c.endB || c.fromA === c.toA) return null
    shift = c.fromA - c.fromB
    for (const ch of c.changes) {
      const [f, t] = [c.fromB + ch.fromB, c.fromB + ch.toB]
      if (to <= f && !(from === to && to === f && f === t)) break
      if (from < t && to > f) return null
      shift = c.fromA + ch.toA - t
    }
    break
  }
  return { from: from + shift, to: to + shift }
}

function update(v: Track, tr: Transaction): Track {
  const effects = tr.effects.filter((e) => e.is(setBase)).map((e) => e.value)
  if (!effects.length && (!v.base || !tr.docChanged)) return v.undo ? { base: v.base, chunks: v.chunks } : v
  let { base, chunks } = v
  let undo: ChangeSet | undefined
  if (effects.length) {
    if (base && tr.docChanged) chunks = Chunk.updateB(chunks, base, tr.newDoc, tr.changes, TYPING)
    for (const e of effects) {
      if (!e.base) chunks = []
      else if (base && e.change) chunks = Chunk.updateA(chunks, e.base, tr.newDoc, e.change, TYPING)
      else chunks = Chunk.build(e.base, tr.newDoc, FIRST)
      undo = base && e.base && e.change ? (undo ? e.change.invert(base).compose(undo) : e.change.invert(base)) : undefined
      base = e.base
    }
  } else if (tr.annotation(fromAgent) || tr.isUserEvent("undo") || tr.isUserEvent("redo")) chunks = Chunk.updateB(chunks, base!, tr.newDoc, tr.changes, FIRST)
  else {
    // The writer's own words, outside the marks: the same change in the base.
    const own: { from: number; to: number; insert: Text }[] = []
    tr.changes.iterChanges((from, to, _f, _t, insert) => {
      const at = toBase(chunks, from, to)
      if (at) own.push({ ...at, insert })
    })
    if (own.length) {
      const change = ChangeSet.of(own, base!.length)
      undo = change.invert(base!)
      base = change.apply(base!)
      chunks = Chunk.updateA(chunks, base, tr.startState.doc, change, TYPING)
    }
    chunks = Chunk.updateB(chunks, base!, tr.newDoc, tr.changes, TYPING)
  }
  // Nothing left to decide.
  if (base && !chunks.length) return NONE
  return { base, chunks, undo }
}

export const track = StateField.define<Track>({ create: () => NONE, update })
export const chunksOf = (s: EditorState) => s.field(track).chunks
export const baseOf = (s: EditorState) => s.field(track).base

export const tracking: Extension = [
  track,
  invertedEffects.of((tr) => {
    const [a, b] = [tr.startState.field(track), tr.state.field(track)]
    return a.base === b.base ? [] : [setBase.of({ base: a.base, change: b.undo })]
  }),
]

const WORD = /[\p{L}\p{M}\p{N}]/u
export type Mark = { from: number; to: number; removed: string; fromA: number; toA: number }

/**
 * A change as an editor would mark it: the words taken out and the words put in. Edits with
 * only a letter or a short word between them are marked as one: a sentence cut into ten
 * pieces cannot be read.
 */
export function marksOf(c: Chunk, base: Text, doc: Text): Mark[] {
  const out: { fromA: number; toA: number; fromB: number; toB: number }[] = []
  for (const ch of c.changes) {
    const last = out[out.length - 1]
    const at = { fromA: c.fromA + ch.fromA, toA: c.fromA + ch.toA, fromB: c.fromB + ch.fromB, toB: c.fromB + ch.toB }
    // Whole words: around an edit both texts are the same, so its ends move together.
    const old = base.sliceString(at.fromA, at.toA)
    const now = doc.sliceString(at.fromB, at.toB)
    if (WORD.test(old[0] ?? "") || WORD.test(now[0] ?? "")) {
      while (at.fromB > (last?.toB ?? c.fromB) && WORD.test(doc.sliceString(at.fromB - 1, at.fromB))) at.fromA--, at.fromB--
    }
    if (WORD.test(old.at(-1) ?? "") || WORD.test(now.at(-1) ?? "")) {
      const next = c.changes[c.changes.indexOf(ch) + 1]
      const stop = next ? c.fromB + next.fromB : Math.min(doc.length, c.endB)
      while (at.toB < stop && WORD.test(doc.sliceString(at.toB, at.toB + 1))) at.toA++, at.toB++
    }
    if (last) {
      const gap = doc.sliceString(last.toB, at.fromB)
      if (!gap.includes("\n") && (gap.length <= 4 || !/\s\S+\s/.test(gap))) {
        last.toA = at.toA
        last.toB = at.toB
        continue
      }
    }
    out.push(at)
  }
  const end = Math.min(doc.length, c.toB)
  return out.map((m) => {
    const [fromA, toA] = [Math.min(m.fromA, base.length), Math.min(m.toA, base.length)]
    return { from: Math.min(m.fromB, doc.length), to: Math.min(m.toB, end), removed: base.sliceString(fromA, toA), fromA, toA }
  })
}

/** One decision: the marks of one paragraph. A chunk of the comparison may join many paragraphs. */
export type Place = { from: number; to: number; gone: boolean; marks: Mark[] } // gone: only whole lines taken out
const placed = new WeakMap<readonly Chunk[], Place[]>()
export function placesOf(s: EditorState): Place[] {
  const { base, chunks } = s.field(track)
  let out = placed.get(chunks)
  if (out) return out
  out = []
  for (const c of chunks) {
    let last: Mark | null = null
    for (const m of marksOf(c, base!, s.doc)) {
      if (last && !s.doc.sliceString(last.to, m.from).includes("\n")) out[out.length - 1].marks.push(m)
      else out.push({ from: 0, to: 0, gone: c.fromB === c.toB, marks: [m] })
      last = m
    }
  }
  for (const p of out) {
    p.from = p.gone ? p.marks[0].from : s.doc.lineAt(p.marks[0].from).from
    p.to = p.gone ? p.from : s.doc.lineAt(p.marks.at(-1)!.to).to
  }
  placed.set(chunks, out)
  return out
}
export const accept = (s: EditorState, i: number) => settle(s, placesOf(s)[i]?.marks ?? [], true)
export const reject = (s: EditorState, i: number) => settle(s, placesOf(s)[i]?.marks ?? [], false)

/** Accept or reject some marks at once and leave the others, as one step to undo. */
export function settle(s: EditorState, marks: Mark[], yes: boolean) {
  const { base } = s.field(track)
  if (!base || !marks.length) return null
  if (!yes) return { changes: marks.map((m) => ({ from: m.from, to: m.to, insert: base.slice(m.fromA, m.toA) })), annotations: fromAgent.of(true), userEvent: "reject" }
  const change = ChangeSet.of(marks.map((m) => ({ from: m.fromA, to: m.toA, insert: s.doc.slice(m.from, m.to) })), base.length)
  return { effects: setBase.of({ base: change.apply(base), change }), userEvent: "accept" }
}
