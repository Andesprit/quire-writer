# Quire Writer

A macOS writing app for Typst, LaTeX, Quarto and Markdown with an AI agent of your choice
(Claude, Codex, Gemini and any other agent in the ACP registry), using your own agent login.
Every change the agent makes waits for your review. In the app it is called Quire.

[![A page of a long document in Quire, with the agent's changes marked in red and the printed page beside it](site/app.webp)](https://andesprit.com/quire-writer/)

Try the red marks on [the website](https://andesprit.com/quire-writer/). It works in the page, with no download.

- One page: your text is a sheet, the preview is the sheet beside it. In a long document the
  page edges on both sides show how far you are and, in red, where the agent changed
  something; click one to go there. A key shows at once, on page 1 and on page 200.
- Find anything (Cmd+P): files, headings and every command in one box. Type / on an empty line
  to insert a heading, a table, an equation and more.
- New document: pick Markdown, Typst, LaTeX, Quarto or Smart, then a folder. It gets a starter
  file (`main.typ`, `main.tex`, `index.qmd` or `main.md`) that shows how that kind of document
  looks. A file already there is never replaced. "Open a folder you already have" does what it says.
- Smart documents: Markdown with a reader beside it. A Comments tab sits next to the preview.
  Tell the reader what the document is for (the brief), put the cursor in a paragraph and
  click Ask (or press Cmd+Alt+M). A voice leaves a comment on the words it is about, and may
  propose a rewrite to accept or discard. Reply to a comment to talk it through, and resolve
  it when done. Voices: Inkling, Staff engineer, Editor, Investor, Professor, and your own
  (Manage voices). Comments use the Edits model. They are kept in `.quire/smart/` in the
  project, so the document stays plain Markdown, and they follow the file when you rename or
  delete it. Any Markdown file can take comments: press Cmd+Alt+M in a paragraph.
- Start page, while no folder is open: the kinds of document, the folders you opened last, and
  the agent. What is missing on this computer shows only when something is missing.
- Chat bar: ask the agent to write or change things in your folder.
- Cmd+K on selected text: ask for an edit of just that part.
- Rewrite menu: select text and a small menu shows under it (or press Cmd+.): bold, italic,
  link and citation, then Formal, Scientific, Friendly, Standard, or Other to say what you want. The new text shows in a
  small window with its changed words marked; Replace puts it in, Discard leaves your text
  as it was. It uses the Edits model, like Cmd+K.
- Autocomplete: grey text after you pause typing, Tab to accept. The ... menu
  at the top right turns it off, chooses its model and changes its instructions.
- Every AI feature has its own model, in its own settings: your agent (ACP), an API
  (OpenAI-compatible, such as Groq or Ollama, or Anthropic-compatible), or Apple's model on
  the Mac itself (macOS 26 with Apple Intelligence on). Autocomplete, Suggestions and Edits
  (Cmd+K and the rewrite menu) are set from the ... menu, the chat from the button under
  its message box. With an API or Apple's model the chat only answers: it cannot change files.
  Apple's model reads about 3,000 words at a time and is weaker at proofreading than the others.
- Suggestions: mistakes underlined in red, as in Grammarly. Click one, or put the cursor on
  it and press Cmd+., to apply the fix or dismiss it. Off until you turn it on:
  Suggestions in the ... menu. It has its own instructions. The whole file is checked,
  then each paragraph again when it changes. Math, code, comments and markup are never
  underlined.
- Track changes: the agent marks your page as an editor does, in red: words taken out are
  struck through, new words are underlined. Accept or reject each paragraph in the margin (or
  Cmd+Return and Cmd+Option+Return), and take a decision back with Cmd+Z. Your own typing is
  never marked. Changes you have not decided wait for you after you quit. Or use
  "Restore files to before this message" in the chat to undo a whole turn.
- Reasons: put the cursor on a red mark and the bar below says why the agent made it, in one
  sentence. Changes of the same kind can be decided together ("14 changes to commas").
- Writing rules: turn down the same kind of change three times and Quire offers one rule in plain
  words, such as "Do not change my commas." The rules are a list in `writing-rules.md` in your
  project. The agent gets them with the chat, Cmd+K, the rewrite menu and suggestions. Write your own there too.
- Live preview, next to the editor:
  - Typst: tinymist. Click text in the preview to jump to it in the editor; the preview
    follows the caret when it moves to another line.
  - LaTeX: the PDF, compiled on every save with your own TeX (`latexmk` from MacTeX or
    TeX Live, or else Tectonic). Chapters with `% !TEX root = main.tex` show the main file.
  - Quarto: `quarto preview`, which renders again on every save.
  - Markdown: drawn as you type, with math. No install needed.
  - PDF, Word or Web (buttons under the preview), for each kind of document. Typst
    and LaTeX start as PDF, Quarto and Markdown as a web page; each kind remembers its choice. The
    other views are the export, made again on every save. Quarto and Markdown as PDF need Quarto.
  - The export button next to them saves the document in the format the preview shows.
- Outline, under the files: the open file's headings with their word counts, and the section you are
  in marked. Click one to go there. Drag a heading, or press Alt+Up / Alt+Down on it, to move the
  whole section with its subsections; Alt+Shift+Left / Right changes its level. One Cmd+Z takes it back.
- Labels: a list under the outline of every label in the project (Typst `<name>`, LaTeX
  `\label{name}`, Quarto `{#sec-name}`), how often it is used, and which ones nothing refers
  to. Click one to go to it. Uses that match no label (or, when a `.bib` file is found, no
  citation key) are listed first as "Points nowhere", with the key you probably meant.
  Press F2 on a label to give it a new name in every file at once, as changes to review.
  Typing `@` or `\ref{` offers the labels and citation keys of the project.
- Cite by DOI or arXiv ID (Cmd+P or /): adds the paper to your `.bib` file and the
  citation at the cursor (`@key`, `\cite{key}` or `[@key]`). Needs the internet (doi.org).
- Export (button under the preview): the whole document as PDF or Word, or as
  OpenDocument, web page, e-book, Markdown, LaTeX or Typst. PDF comes from Typst built into
  the app (Typst), your TeX (LaTeX) or Quarto (Quarto, Markdown); Quarto documents get the
  other formats from Quarto, the rest from Pandoc (or the copy inside Quarto). Citations
  become formatted references. Build files stay out of the project.
- One look for documents: web pages and Word files from Typst, LaTeX and Markdown, and the
  Markdown preview, set the text in a book face with clean headings, tinted tables, quotes
  and code. Quarto documents keep Quarto's look and their own settings.
- Files (Cmd+Shift+E goes to them and back to the text; arrows move in the list): new file, new folder, rename (F2), move by dragging, delete (moves to the
  macOS Trash), right-click menu (or Shift+F10). Links and paths in other files follow a rename or a move.
- Go anywhere: Cmd+P finds files, headings and commands. In it, > shows only commands (also
  Cmd+Shift+P), @ only headings (Cmd+Shift+O) and # only labels. Cmd+[ goes back to the place before.
- Search in all files (Cmd+Shift+F) and replace in all of them, as changes to review, with one Undo.
- Find in the open file (Cmd+F), with Enter or Cmd+G for the next match; Cmd+Option+F also replaces.
- Problems: what stops a Typst or LaTeX document from compiling is underlined in the text and
  counted under the page. F8 goes to the next one, Alt+Enter applies the fix when there is one.
  Before an export the app says what is still wrong.
- Pictures: paste one, or drag it from Finder. It goes into `figures/` and a figure block into the text.
- Focus mode (Cmd+Shift+Return): the page alone, with a writing goal if you set one.
- Earlier versions of a file (the ... menu): compare them with the text now and put one back.
- Saving: auto save (default) or manual with Cmd+S; switch in the ... menu. The window always
  says if the text is saved, and nothing closes or replaces text the disk does not have
  without asking, also when you quit from the Dock or log out. A save changes only the lines you
  changed: Windows line endings stay as they are. If the open file is deleted by another app, one click puts it back.
- Formatting: headings, bold, italic, math, lists, links, citations, footnotes, figures and
  tables, in the markup of the open file's language, from Cmd+P, / or their shortcuts.
- Looks (the ... menu): Quire light and dark, which follow the system, then Series, Coupon,
  Slate, VS Code Light and VS Code Dark. The preview of a web page is dark in a dark look; what
  you export is always white.
- Every shortcut in one list: Cmd+Shift+/.
- Updates itself: a new version installs in the background and opens at the next start.
  Quire > Check for Updates looks right away.

## Install

Download the `.dmg` of the [latest release](https://github.com/Andesprit/quire-writer/releases/latest),
open it and drag Quire to Applications. Needs a Mac with Apple Silicon.

The agents run with your own tools and login: Node.js (22 or newer for Claude;
`brew install node`), and the agent's own sign-in (Claude Code, Codex). Quire > Check
Setup lists what the agent and each preview need, with the command that installs what is
missing. When an agent cannot start, the chat says why, with what the agent printed. The
whole log is in `~/Library/Logs/com.andesprit.quire/agent.log`. Known problems and their
fixes: [Troubleshooting](https://andesprit.com/quire-writer/troubleshooting.html).

Linux (x86_64) is experimental: take the `.AppImage` (most systems) or the `.deb` (Debian,
Ubuntu) from the same release. It is built and started on every change, but used far less
than the Mac app: please report what does not work. On Linux the shortcuts are Ctrl where
the app says Cmd, there is no menu bar, and the Quire themes fall back to other fonts.

## Privacy

Quire has no account, no telemetry and no server of its own. Your files stay on your Mac.
It goes online only for these:

- Your agent: it runs on your Mac with your own login. For chat, Cmd+K and autocomplete it
  sends your request and the parts of your project it reads to its provider. That
  provider's terms apply.
- An API, for any feature you set to one: what that feature sends goes to the address you
  give, and that provider's terms apply. Autocomplete sends the text around the cursor,
  Cmd+K and the rewrite menu the selection and the text around it, the chat your message,
  the open file and the selection. With a local one (Ollama) it stays on your Mac. API keys
  are kept with the app's settings on your Mac, not encrypted.
- Suggestions, if you turn them on: the whole open file goes to the model you choose, then
  each paragraph you change.
- Smart documents, when you click Ask or reply: the brief, the voice, the paragraph and the
  document around it (up to about 12,000 characters) go to the Edits model.
- Apple's model runs on your Mac: nothing is sent anywhere.
- Starting an agent the first time: `npx` or `uvx` download it from npm or PyPI.
- Citations by DOI or arXiv ID: one request to doi.org.
- Updates: a check on GitHub at start, once a day and when you choose Check for Updates, then
  the download of a new version.

Your own TeX, Quarto or Pandoc may go online on their own, for example to fetch packages.

## Run (macOS)

Needs Rust, `node`, `tinymist` (`brew install tinymist`), and an agent you are logged in
to (for Claude: Claude Code). For the LaTeX preview: MacTeX or Tectonic
(`brew install tectonic`). For the Quarto preview and Markdown PDF: Quarto. For Word and the
other export formats: Pandoc (`brew install pandoc`) or Quarto, which carries its own.

On Linux, also install Tauri's libraries (Debian and Ubuntu:
`sudo apt install libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf`), and
name the tinymist copy below `tinymist-x86_64-unknown-linux-gnu`.

```bash
cd web && npm install && npm run build && cd ..
mkdir -p build/bin && cp "$(which tinymist)" build/bin/tinymist-aarch64-apple-darwin  # once
cargo run --manifest-path src-tauri/Cargo.toml -- sample
```

It opens the app in its own window, with the `sample` folder. Press Cmd+P for a new document
or another folder. The page is built into the program: after changing `web/`, run
`npm run build` there again before `cargo run`.

Checks: `cd web && npm run check` (types and self-checks) and
`cargo test --manifest-path src-tauri/Cargo.toml`.

## Build the app (macOS)

Also needs the Tauri CLI (`cargo install tauri-cli --version "^2" --locked`).

```bash
./build-app.sh
```

The `.app` and `.dmg` land in `src-tauri/target/release/bundle/`. The app carries tinymist;
LaTeX and Quarto previews use the TeX and Quarto installed on the Mac. Agents still need
their own tools (most need Node) and login. For Grammarly, use the Grammarly for Mac app.
App and agent logs: `~/Library/Logs/com.andesprit.quire/agent.log`.

## Release

1. Set the new version in `src-tauri/Cargo.toml` (the only place it lives) and commit.
2. Tag and push: `git tag v0.2.0 && git push origin main v0.2.0`.
3. The Release workflow builds, signs and notarizes the app and makes a draft release with
   the `.dmg`, the update bundle and `latest.json`. Publish the draft: from then on, installed
   copies find the update (they check at start and once a day).

The workflow needs these repository secrets:

- `TAURI_SIGNING_PRIVATE_KEY`: signs the updates (its public key is in `tauri.conf.json`).
  Lose it and installed copies can never update again: keep a backup.
- Apple, to sign and notarize: `APPLE_CERTIFICATE` (the Developer ID Application `.p12`,
  base64), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`
  (`Developer ID Application: Name (TEAMID)`), `APPLE_ID`, `APPLE_PASSWORD` (an app-specific
  password) and `APPLE_TEAM_ID`. Without them the app is signed ad hoc and macOS warns on
  first open.

## How it works

- `src-tauri/`: one Rust program that shows the page in a window. The page and the Rust side
  talk through Tauri's own messages: there is no server and no open port.
- `src-tauri/src/project.rs`: the open folder: files, previews, export, citations. Any file
  change not made by the editor becomes a change to review. LaTeX build files go to a
  temporary folder, not into the project. The preview loads from `quire://localhost`, an
  address only the app has: the Markdown and PDF viewers, the project's images, the PDF.
- `src-tauri/src/agent.rs`: talks ACP to one agent process with four sessions: chat, inline edits,
  autocomplete and suggestions (the last two start on the smallest model the agent offers).
  Each can skip the agent: one curl request to an OpenAI- or Anthropic-compatible API, or a
  call to `quire-apple`, a small Swift program in `src-tauri/apple/` that asks Apple's
  on-device model. build-app.sh builds it, and the Mac app carries it next to tinymist. Agents come from `agents.json`, a copy
  of the ACP registry. With flow-atelier installed, `atelier harness sync` writes a newer
  copy that the app uses instead. An agent that quits on its own is started again, unless it
  quits within 30 seconds of starting; then a click on Agent in the top bar starts it.
- `src-tauri/templates/`: the starter files of a new document, built into the program.
- `web/`: the page. `main.ts` connects everything, `editor.ts` is the text (CodeMirror 6, which
  draws only the lines on screen), `marks.ts` the red marks, `why.ts` the reasons beside them, `edges.ts` the page edges,
  `box.ts` the search box and the / menu, `format.ts` the markup of each language, `chat.ts`
  the chat and `ui.ts` small shared helpers. `web/markdown.ts` draws the Markdown preview
  (marked and KaTeX) one block at a time (`blocks.ts`), `web/pdf.ts` the PDFs (pdf.js), `web/docx.ts` the Word files
  (docx-preview) and `web/html.ts` the web pages.

## Contributing

Bug reports, ideas and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md).
Every commit needs a `Signed-off-by` line (the Developer Certificate of Origin):
`git commit -s`. Security problems go to a private report: see [SECURITY.md](SECURITY.md).

## License

GPL-3.0-or-later. See `LICENSE`.

## Credits

- Icons: [Codicons](https://github.com/microsoft/vscode-codicons) by Microsoft, CC BY 4.0.
- Manuscript font: [Literata](https://github.com/googlefonts/literata) by TypeTogether, SIL Open Font License 1.1.
- Markdown: [marked](https://github.com/markedjs/marked), MIT. Math: [KaTeX](https://katex.org), MIT.
- PDF: [pdf.js](https://github.com/mozilla/pdf.js) by Mozilla, Apache 2.0.
- Typst preview: [tinymist](https://github.com/Myriad-Dreamin/tinymist), Apache 2.0, bundled with the app.
- Typst PDF, Word and web page: [Typst](https://github.com/typst/typst), Apache 2.0, built into
  the app, with its fonts Libertinus, New Computer Modern and DejaVu Sans Mono (their own free
  licenses).
