// Text changes, used to keep unsaved typing when the file changes on disk.
import { Text } from "@codemirror/state"
import { presentableDiff } from "@codemirror/merge"

export type Change = { from: number; to: number; insert: string }

/** The editor's lines, whatever ends them in the file. */
export const toText = (s: string) => Text.of(s.split(/\r\n?|\n/))

/** The replacements that turn a into b, whole words at a time, found in about a tenth of a second. */
export function changesTo(a: string, b: string): Change[] {
  return presentableDiff(a, b, { timeout: 100 }).map((c) => ({ from: c.fromA, to: c.toA, insert: b.slice(c.fromB, c.toB) }))
}

/**
 * `mine` and `theirs` both started from `base`. Returns the changes that bring theirs into
 * mine, or null when both touched the same place and a person has to choose.
 */
export function merge(base: string, mine: string, theirs: string): Change[] | null {
  const own = changesTo(base, mine)
  const out: Change[] = []
  for (const t of changesTo(base, theirs)) {
    let shift = 0
    for (const m of own) {
      if (m.to < t.from) shift += m.insert.length - (m.to - m.from)
      else if (m.from <= t.to) return null
    }
    out.push({ from: t.from + shift, to: t.to + shift, insert: t.insert })
  }
  return out
}

/** The smallest single replacement that turns a into b. */
export function minimalChange(a: string, b: string): Change {
  let s = 0
  while (s < a.length && s < b.length && a[s] === b[s]) s++
  let e = 0
  while (e < a.length - s && e < b.length - s && a[a.length - 1 - e] === b[b.length - 1 - e]) e++
  return { from: s, to: a.length - e, insert: b.slice(s, b.length - e) }
}
