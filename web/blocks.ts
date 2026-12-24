// The Markdown preview's document as a list of blocks (a heading, a paragraph, a list, a table).
// A change in the text re-reads only the blocks around it: at 200 pages that is the difference
// between a second and a millisecond.
import { Lexer, type Token, type Tokens } from "marked"

export type Block = { raw: string; tokens: Token[] }
/** Blocks [at, at + removed) make way for `added`. */
export type Patch = { at: number; removed: number; added: Block[] }

type Links = Record<string, unknown>
const read = (src: string, links: Links): Block[] => {
  const lexer = new Lexer()
  ;(lexer.tokens as unknown as { links: Links }).links = links
  const out: Block[] = []
  for (const t of lexer.lex(src)) {
    const last = out[out.length - 1]
    // Blank lines go with the block before them.
    if (last && t.type === "space") {
      last.raw += t.raw
      last.tokens.push(t)
    } else out.push({ raw: t.raw, tokens: [t] })
  }
  return out
}
const isDef = (b: Block) => b.tokens.some((t) => t.type === "def")

export class Doc {
  text = ""
  blocks: Block[] = []
  links: Links = {}

  /** A new text. Returns what changes in the blocks: nothing, when they are the same. */
  set(text: string): Patch | null {
    this.text = text
    this.links = Object.create(null)
    return this.swap(0, this.blocks.length, read(text, this.links))
  }

  /** One replacement in the text. Null when no block changed. */
  edit(from: number, to: number, insert: string): Patch | null {
    const delta = insert.length - (to - from)
    this.text = this.text.slice(0, from) + insert + this.text.slice(to)
    if (/\r|\t/.test(insert)) return this.set(this.text)
    // The blocks it touches, and one on each side: a paragraph can join the one before it.
    let first = 0
    let start = 0
    while (first < this.blocks.length && start + this.blocks[first].raw.length < from) start += this.blocks[first++].raw.length
    if (first > 0) start -= this.blocks[--first].raw.length
    let last = first
    let end = start
    while (last < this.blocks.length && end <= to) end += this.blocks[last++].raw.length
    // Read on until the reading meets the old blocks again. An opened code block runs further.
    for (let more = 1; ; more *= 4) {
      for (let k = 0; k < more && last < this.blocks.length; k++) end += this.blocks[last++].raw.length
      const all = last === this.blocks.length
      const links = Object.assign(Object.create(null), this.links)
      const got = read(this.text.slice(start, end + delta), links)
      const old = this.blocks.slice(first, last)
      // Links are defined for the whole document: a changed one changes blocks anywhere.
      if (old.some(isDef) || got.some(isDef)) return this.set(this.text)
      if (all || (got.length > 1 && got[got.length - 1].raw === old[old.length - 1].raw)) return this.swap(first, last - first, got)
    }
  }

  // Keep the blocks that stay the same at both ends: their drawing stays too.
  private swap(at: number, removed: number, added: Block[]): Patch | null {
    const old = this.blocks
    while (removed && added.length && old[at].raw === added[0].raw && !isDef(old[at])) {
      at++
      removed--
      added = added.slice(1)
    }
    while (removed && added.length && old[at + removed - 1].raw === added[added.length - 1].raw && !isDef(old[at + removed - 1])) {
      removed--
      added = added.slice(0, -1)
    }
    if (!removed && !added.length) return null
    old.splice(at, removed, ...added)
    return { at, removed, added }
  }

  /** The block at a position in the text, and where it starts. */
  at(pos: number): { index: number; from: number } {
    let from = 0
    let index = 0
    while (index < this.blocks.length - 1 && from + this.blocks[index].raw.length <= pos) from += this.blocks[index++].raw.length
    return { index, from }
  }
  startOf(index: number) {
    let from = 0
    for (let i = 0; i < index; i++) from += this.blocks[i].raw.length
    return from
  }
}
export type { Tokens }
