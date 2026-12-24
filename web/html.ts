// Web page preview: the .html the app built, shown as a browser shows it. A new version
// is drawn out of sight and takes the place of the old one at the same scroll position: the
// writer never sees an empty page or the top of it.
let page = document.getElementById("page") as HTMLIFrameElement
const note = document.getElementById("note")!
let latest = 0 // a newer load wins over an older one still running

function say(text: string, busy = false) {
  note.textContent = text
  note.className = busy ? "busy" : ""
}

async function load() {
  const id = ++latest
  const res = await fetch(`/html?v=${Date.now()}`)
  if (!res.ok || id !== latest) return // not built yet: the note says it is converting
  const html = await res.text()
  if (id !== latest) return
  document.querySelectorAll("iframe.next").forEach((el) => el.remove())
  const next = page.cloneNode() as HTMLIFrameElement
  next.classList.add("next")
  next.onload = () => {
    if (!next.isConnected) return // a newer version came while this one loaded
    next.contentWindow?.scrollTo(0, page.contentWindow?.scrollY ?? 0)
    next.classList.remove("next")
    page.remove()
    page = next
    say("")
  }
  next.srcdoc = html
  page.after(next)
}

// The editor passes on what the app reports about each build.
window.addEventListener("message", (e) => {
  if (e.source !== parent) return
  const m = e.data
  // A new build replaces the shown version without a word; only a first one says so.
  if (m?.running) {
    if (!page.srcdoc) say("Converting to a web page…", true)
  } else if (m?.ok) load()
  else if (m?.log) say(m.log)
})

load()
