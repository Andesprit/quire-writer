// Finding an item by a few typed letters: for the command box and the "/" menu.

export type Item = { group: string; label: string; hint?: string; keys?: string; icon: string; indent?: number; words?: string; run: () => void }

const starts = (l: string, at: number) => at === 0 || /[\s/._-]/.test(l[at - 1])
/** Where the letters stand together in the label: at the start of a word when they can, else anywhere. */
function place(l: string, q: string) {
  for (let at = l.indexOf(q); at >= 0; at = l.indexOf(q, at + 1)) if (starts(l, at)) return at
  return l.indexOf(q)
}

/** The letters of the label that answer the query, as ranges, to show why it was found. */
export function matched(label: string, query: string): [number, number][] {
  const [l, q] = [label.toLowerCase(), query.toLowerCase().trim()]
  if (!q || l.length !== label.length) return []
  const at = place(l, q)
  if (at >= 0) return [[at, at + q.length]]
  const words = q.split(/\s+/).map((w) => [place(l, w), w.length])
  if (words.length > 1 && words.every(([a]) => a >= 0)) return words.map(([a, n]): [number, number] => [a, a + n]).sort((a, b) => a[0] - b[0])
  const out: [number, number][] = []
  let i = 0
  for (let k = 0; k < l.length && i < q.length; k++) if (l[k] === q[i]) i++, out.push([k, k + 1])
  return i === q.length ? out : []
}

/** How well an item answers the typed letters: 0 when it does not, more when earlier and closer together. */
export function score(label: string, query: string): number {
  const [l, q] = [label.toLowerCase(), query.toLowerCase().trim()]
  if (!q) return 1
  const at = place(l, q)
  // "tex" means the .tex files first.
  if (at >= 0) return 1000 - Math.min(at, 400) + (starts(l, at) ? 500 : 0) + (l.endsWith(`.${q}`) ? 60 : 0) - Math.min(l.length, 99)
  // Every word of the query begins a word of the label, or its letters come in order.
  if (q.includes(" ") && q.split(/\s+/).every((w) => l.split(/[\s/._-]+/).some((x) => x.startsWith(w)))) return 400
  // Its letters in order, best from the start of a word.
  let best = 0
  for (let from = l.indexOf(q[0]); from >= 0; from = l.indexOf(q[0], from + 1)) {
    let [i, gaps] = [0, 0]
    for (let k = from; k < l.length && i < q.length; k++) {
      if (l[k] === q[i]) i++
      else gaps++
    }
    if (i < q.length) break
    if (gaps <= q.length * 3) best = Math.max(best, 200 - Math.min(gaps, 100) + (starts(l, from) ? 20 : 0))
  }
  return best
}

export function search(items: Item[], query: string, most = 60): Item[] {
  if (!query.trim()) return items.slice(0, most)
  return items
    .map((it, i) => ({ it, i, s: Math.max(score(it.label, query), it.words ? score(it.words, query) * 0.6 : 0) }))
    .filter((x) => x.s > 0)
    .sort((a, b) => b.s - a.s || a.i - b.i)
    .slice(0, most)
    .map((x) => x.it)
}
