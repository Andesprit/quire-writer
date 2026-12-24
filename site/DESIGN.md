# Website design

The website is the app: a white sheet on a cool desk, black ink, and red only for what an agent
changed. See `DESIGN.md` in the root for the rules. What is special here:

- **The product is the hero.** A small copy of the editor works in the first view: type in it,
  ask for changes, accept, reject, undo. Its answers are prepared and it says so. It sends nothing.
- **Light on data.** One font file, one stylesheet, no framework, no video, one picture.
- **It works without scripts.** The marks and the printed page are in the HTML.
- **The looks are tokens.** "Pick your paper" sets `data-look` on the page. When a token changes
  in `web/style.css` or `web/themes.css`, change it at the top of `site/style.css` too.
- Text is at least 4.5:1 on its background and never under 14 px.
