# Design

**One idea: the document is paper.** A quire is a stack of folded sheets. The window is a desk
with two sheets on it: what you write and how it prints. Tools stay off the desk until asked for.

## Rules

- **The page edges** show the length, the place and the red marks. They are on every document
  longer than a page, on the start page (each recent folder has its own stack) and nowhere as
  decoration.
- **Red is the editor's pencil.** Only for what an agent changed or what needs the writer. Words
  taken out are also struck through and new ones underlined, so colour is never the only sign.
- **Blue is a guide**: links, focus, the words a comment is about.
- **Lines before boxes, boxes before shadows.** Only things that float have a shadow.
- **Nothing moves while you write.** Only opacity and transform, 120 to 250 ms, and none when the
  system asks for less motion.
- **One place for each tool.** Cmd+P for everything, / to insert, the selection menu for words,
  the ... menu for settings. A new tool goes there, not in the bar.

## Tokens

They live at the top of `web/style.css` (Quire light and dark) and in `web/themes.css` (the
other looks). A look sets tokens and little else. Main ones: `--desk`, `--sheet`, `--fg`,
`--muted`, `--border`, `--input-border`, `--focus`, `--pen`, `--pen-out`, `--note`, `--edge`.

- Text on its background is at least 4.5:1, field borders 3:1, in every look.
- Text is never under 12 px. The manuscript is Literata, 18 px on a 620 px line, about 70
  characters. Tools use the system font. Fonts are inside the app.
- A web preview takes the sheet's colour in a dark look. PDF, Word and every export stay white.
