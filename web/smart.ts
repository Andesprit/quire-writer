// Smart documents: the brief, the voices and the comments, and finding each comment's words
// in the text again after edits. No page state here, so it can be tested on its own.

export type Voice = { id: string; name: string; style: string }
export type Turn = { who: "voice" | "writer"; text: string }
/** A comment on `quote`, the words it is about, last seen at `at` in the text. */
export type Comment = { id: string; voice: string; quote: string; at: number; rewrite: string; thread: Turn[] }
export type Smart = { brief: string; voice: string; comments: Comment[] }

export const VOICES: Voice[] = [
  { id: "inkling", name: "Inkling", style: "A curious, warm, sharp reader. Asks the one question the writer missed, notices a wrong assumption, and explains only the thing they are stuck on." },
  { id: "staff", name: "Staff engineer", style: "Thinks about scale, failure modes, edge cases, data and cost. Asks what breaks first and what happens at ten times the load." },
  { id: "editor", name: "Editor", style: "Cares about audience and clarity. Asks who this is for, what the claim really is, and which word is doing too much." },
  { id: "investor", name: "Investor", style: "Asks whether it moves a number that matters, what it costs, what evidence supports it, and what the downside is." },
  { id: "professor", name: "Professor", style: "Wants first principles. Asks for definitions, why this tool fits this problem, and what would change the answer." },
]

export const BRIEFS = ["Quiz me before the exam", "Talk me out of bad ideas", "Help me plan", "Be brutal", "Keep it light"]

const str = (v: unknown) => (typeof v === "string" ? v : "")

/** A side file as read from disk, made safe: anything missing or of the wrong kind is dropped. */
export function readSmart(data: unknown): Smart {
  const d = (data && typeof data === "object" ? data : {}) as Record<string, unknown>
  const comments = (Array.isArray(d.comments) ? d.comments : []).flatMap((c: any): Comment[] => {
    if (!c || typeof c !== "object" || !str(c.id) || !str(c.quote)) return []
    const thread = (Array.isArray(c.thread) ? c.thread : []).flatMap((t: any): Turn[] =>
      t && (t.who === "voice" || t.who === "writer") && str(t.text) ? [{ who: t.who, text: t.text }] : [],
    )
    if (!thread.length) return []
    return [{ id: c.id, voice: str(c.voice) || "inkling", quote: c.quote, at: typeof c.at === "number" ? c.at : 0, rewrite: str(c.rewrite), thread }]
  })
  return { brief: str(d.brief), voice: str(d.voice) || "inkling", comments }
}

/** The model's answer: the words it is about, its comment and a rewrite of the words, or null. */
export function readReply(reply: string): { quote: string; comment: string; rewrite: string } | null {
  const start = reply.indexOf("{")
  const end = reply.lastIndexOf("}")
  if (start < 0 || end < start) return null
  try {
    const o = JSON.parse(reply.slice(start, end + 1))
    const comment = str(o?.comment).trim()
    if (!comment) return null
    const quote = str(o.quote).trim()
    const rewrite = str(o.rewrite).trim()
    return { quote, comment, rewrite: rewrite === quote ? "" : rewrite }
  } catch {
    return null
  }
}

/**
 * Where `quote` is in `text`: the copy nearest to `hint`, where it was last seen. -1 when the
 * words are gone. A model often changes the spaces or line breaks of what it copies, so runs of
 * space count as one.
 */
export function locate(text: string, quote: string, hint: number): { from: number; to: number } | null {
  const words = quote.trim().split(/\s+/).filter(Boolean)
  if (!words.length) return null
  const re = new RegExp(words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("\\s+"), "g")
  let best: { from: number; to: number } | null = null
  for (const m of text.matchAll(re)) {
    const found = { from: m.index, to: m.index + m[0].length }
    if (!best || Math.abs(found.from - hint) < Math.abs(best.from - hint)) best = found
  }
  return best
}

/** The paragraph (a run of non-blank lines) that holds `pos`, or null on a blank line. */
export function paragraphAt(text: string, pos: number): { from: number; to: number } | null {
  // The same runs as Suggestions' paragraphs.
  for (const m of text.matchAll(/[^\n]*\S[^\n]*(?:\n[^\n]*\S[^\n]*)*/g)) {
    if (m.index <= pos && pos <= m.index + m[0].length) return { from: m.index, to: m.index + m[0].length }
  }
  return null
}

/** The document around `pos`, at most `max` characters, so a long one still fits a prompt. */
export function around(text: string, pos: number, max = 12000): string {
  if (text.length <= max) return text
  const from = Math.max(0, Math.min(pos - max / 2, text.length - max))
  return `${from > 0 ? "[...]\n" : ""}${text.slice(from, from + max)}${from + max < text.length ? "\n[...]" : ""}`
}

/** The talk about a comment, for the model: its own words and the writer's replies. */
export const threadText = (c: Comment) => c.thread.map((t) => `${t.who === "voice" ? "You" : "Writer"}: ${t.text}`).join("\n")

/** What the model is told it is: the voice's name and how it reads. */
export const voicePrompt = (v: Voice) => `You are ${v.name}. ${v.style}`
