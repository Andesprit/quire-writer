// LaTeX preview: the PDF the app compiled, drawn with pdf.js. A new version replaces the
// old one in place, so the writer keeps their page.
import * as pdfjs from "pdfjs-dist"
import worker from "pdfjs-dist/build/pdf.worker.min.mjs?url"

pdfjs.GlobalWorkerOptions.workerSrc = worker

const pages = document.getElementById("pages")!
const note = document.getElementById("note")!
let latest = 0 // a newer load wins over an older one still running
// The document shown and the observer that draws its pages as they scroll in. Each document
// runs its own pdf.js worker, so an old one is destroyed once a new one replaces it.
let shown: pdfjs.PDFDocumentProxy | null = null
let seen: IntersectionObserver | null = null

function say(text: string, busy = false) {
  note.textContent = text
  note.className = busy ? "busy" : ""
}

const drawing = new WeakMap<HTMLCanvasElement, pdfjs.RenderTask>()
async function draw(page: pdfjs.PDFPageProxy, canvas: HTMLCanvasElement, width: number) {
  const scale = width / page.getViewport({ scale: 1 }).width
  const viewport = page.getViewport({ scale: scale * devicePixelRatio })
  canvas.width = viewport.width
  canvas.height = viewport.height
  canvas.style.width = `${width}px`
  const task = page.render({ canvas, viewport })
  drawing.set(canvas, task)
  await task.promise.catch(() => {}) // stopped: the page left the view
}

async function load() {
  const id = ++latest
  let doc: pdfjs.PDFDocumentProxy
  try {
    doc = await pdfjs.getDocument({ url: `/pdf?v=${Date.now()}` }).promise
  } catch {
    return // no PDF yet: the note says it is compiling
  }
  if (id !== latest) return doc.loadingTask.destroy()
  const width = Math.min(pages.clientWidth - 32, 1000)
  // Draw the pages in view first, then swap, so the new version appears without a blank.
  const old = [...pages.children].map((c) => c.getBoundingClientRect())
  const inView = old.flatMap((r, i) => (r.bottom > 0 && r.top < innerHeight ? [i] : []))
  const canvases: HTMLCanvasElement[] = []
  const drawn: Promise<void>[] = []
  // All pages asked for at once: one by one, each waits for the worker's answer to the last.
  const all = await Promise.all(Array.from({ length: doc.numPages }, (_, i) => doc.getPage(i + 1)))
  for (const [i, page] of all.entries()) {
    const canvas = document.createElement("canvas")
    const vp = page.getViewport({ scale: 1 })
    canvas.style.width = `${width}px`
    canvas.style.aspectRatio = `${vp.width} / ${vp.height}`
    canvases.push(canvas)
    if (inView.includes(i) || (!old.length && i < 2)) drawn.push(draw(page, canvas, width))
    else canvas.dataset.empty = "1"
  }
  await Promise.all(drawn)
  if (id !== latest) return doc.loadingTask.destroy()
  const y = scrollY
  pages.replaceChildren(...canvases)
  scrollTo(0, y)
  seen?.disconnect()
  shown?.loadingTask.destroy()
  shown = doc
  // The rest are drawn as they come near the view, and let go of when they are far from it: a
  // drawn page takes about 7 MB.
  const observer = new IntersectionObserver((entries) => {
    for (const e of entries) {
      const canvas = e.target as HTMLCanvasElement
      if (e.isIntersecting && canvas.dataset.empty) {
        delete canvas.dataset.empty
        draw(all[canvases.indexOf(canvas)], canvas, width)
      } else if (!e.isIntersecting && !canvas.dataset.empty) {
        canvas.dataset.empty = "1"
        drawing.get(canvas)?.cancel()
        canvas.width = canvas.height = 0
      }
    }
  }, { root: document, rootMargin: "100%" })
  for (const c of canvases) observer.observe(c)
  seen = observer
}

// The editor passes on what the app reports about each compile.
window.addEventListener("message", (e) => {
  if (e.source !== parent) return
  const m = e.data
  // A new build replaces the shown version without a word; only a first one says so.
  if (m?.running) {
    if (!pages.children.length) wait()
  } else if (m?.ok) {
    say("")
    load()
  } else if (m?.structured) say("")
  else if (m?.log) say(m.log)
})

// The first build can take minutes: TeX downloads its fonts and packages once.
let waiting = 0
function wait() {
  say("Compiling…", true)
  clearTimeout(waiting)
  waiting = window.setTimeout(() => {
    if (note.className === "busy" && note.textContent) say("Still compiling. The first time can take a few minutes, while TeX downloads what it needs.", true)
  }, 6000)
}
wait()

let resized = 0
addEventListener("resize", () => {
  clearTimeout(resized)
  resized = window.setTimeout(load, 200)
})

load().then(() => pages.children.length && say(""))
parent.postMessage("ready", "*") // a build may have ended while this page loaded: ask for its result
