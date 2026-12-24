// How many page edges lie on each side of the page the writer is on.

/** Characters on a printed page, roughly. */
const PAGE = 2400
export const MOST = 14 // edges a side

export type Edge = { from: number; to: number; red: boolean }

/**
 * The edges on each side of the page at `pos`, the nearest first. Each stands for one page, or
 * in a long document for several.
 */
export function edgesOf(length: number, pos: number, marks: readonly number[], most = MOST): { left: Edge[]; right: Edge[]; page: number; pages: number } {
  const pages = Math.max(1, Math.ceil(length / PAGE))
  const page = Math.min(pages - 1, Math.floor(pos / PAGE))
  const each = Math.max(1, Math.ceil((pages - 1) / most))
  const edge = (a: number, b: number): Edge => {
    const [from, to] = [Math.max(0, a) * PAGE, Math.min(pages, b) * PAGE]
    return { from, to, red: marks.some((m) => m >= from && (m < to || (b >= pages && m >= from))) }
  }
  const left: Edge[] = []
  const right: Edge[] = []
  for (let p = page; p > 0; p -= each) left.push(edge(p - each, p))
  for (let p = page + 1; p < pages; p += each) right.push(edge(p, p + each))
  return { left, right, page, pages }
}
