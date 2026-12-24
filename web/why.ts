// Why the agent changed something, and what kind of change it is. The agent ends its answer with
// a block of notes (agent.rs asks for it); the page shows each note beside its red mark, never in
// the chat. Marks that change only a comma or a capital get their kind from the text itself.
export type Note = { file: string; was: string; now: string; why: string; kind: string }
/** The words of a mark, and its paragraph with where it is in it. */
type Words = { was: string; now: string; line?: string; at?: number }

/** The agent's answer without its notes, and the notes. A block still on its way is left out too. */
export function splitNotes(reply: string): { text: string; notes: Note[] } {
  const notes: Note[] = []
  const text = reply.replace(/\n*```marks[ \t]*\n([\s\S]*?)(?:```|$)|\n*`{1,3}(?:m|ma|mar|mark|marks)?$/g, (_, lines?: string) => {
    for (const line of lines?.split("\n") ?? []) {
      try {
        const n = JSON.parse(line)
        const [file, was, now, why] = ["file", "was", "now", "why"].map((k) => (typeof n[k] === "string" ? n[k].trim() : ""))
        if (why && (was || now)) notes.push({ file, was, now, why: why.length > 160 ? `${why.slice(0, 159)}…` : why, kind: plainKind(n.kind) })
      } catch {} // a line cut short, or not a note
    }
    return ""
  })
  return { text, notes }
}

/** The agent's name for a kind of change goes into a rule for later: a few words, nothing else. */
function plainKind(kind: unknown): string {
  const k = typeof kind === "string" ? kind.trim().toLowerCase() : ""
  return /^[\p{L}][\p{L} -]{1,28}$/u.test(k) ? k : ""
}

const flat = (s: string) => s.replace(/\s+/g, " ").trim()
/** The note about a mark: the words must be the mark's own, or the mark a part of the note's. */
export function noteFor(notes: Note[], path: string, mark: Words): Note | null {
  const [was, now] = [flat(mark.was), flat(mark.now)]
  let best: Note | null = null
  let score = 0
  for (const n of notes) {
    if (n.file && n.file !== path && !path.endsWith(`/${n.file}`) && !n.file.endsWith(`/${path}`)) continue
    const [a, b] = [flat(n.was), flat(n.now)]
    // Both sides must agree: "the" alone says nothing about which change this is.
    if (!a.includes(was) || !b.includes(now)) continue
    const here = n.now !== "" && covers(mark, n.now)
    // A comma or a "the" on its own is everywhere: the note's words must stand around this one.
    if (!here && (!was || !now) && was.length + now.length < 4 && (a !== was || b !== now)) continue
    const s = (was.length + now.length + 1) / (a.length + b.length + 1) + (here ? 1 : 0)
    if (s > score) [best, score] = [n, s]
  }
  return best
}

function covers({ now, line = "", at = 0 }: Words, words: string): boolean {
  for (let i = line.indexOf(words); i >= 0; i = line.indexOf(words, i + 1)) if (i <= at && at + now.trimEnd().length <= i + words.length) return true
  return false
}

const SIGNS: [string, RegExp][] = [
  ["semicolons", /;/g],
  ["dashes", /[–—]|(?<=\s)-(?=\s)/g],
  ["hyphens", /-/g],
  ["colons", /:/g],
  ["commas", /[,،]/g],
  ["apostrophes", /(?<=\p{L})['’](?=\p{L})/gu],
  ["quotation marks", /["“”„«»'‘’]/g],
  ["exclamation marks", /[!¡]/g],
  ["full stops", /[.…]/g],
]
/** What a change that keeps every word is about ("commas"), or "" when words changed. */
export function signsOf({ was, now }: Words): string {
  const words = (s: string) => s.match(/[\p{L}\p{M}\p{N}]+/gu)?.join("") ?? ""
  if (words(was).toLowerCase() !== words(now).toLowerCase()) return ""
  const count = (s: string, r: RegExp) => s.match(r)?.length ?? 0
  for (const [name, sign] of SIGNS) if (count(was, sign) !== count(now, sign)) return name
  return words(was) !== words(now) ? "capital letters" : ""
}

export const kindOf = (notes: Note[], path: string, mark: Words) => signsOf(mark) || noteFor(notes, path, mark)?.kind || ""

export const ruleFor = (kind: string) => `Do not change my ${kind}.`
