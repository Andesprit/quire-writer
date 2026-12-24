# Product

<!-- impeccable:product-schema 1 -->

## Platform

desktop (macOS; Linux builds are experimental)

## Users

Academics writing in Typst, LaTeX, Quarto or Markdown: papers, theses and reports with math, figures, tables and
citations. They work in long sessions on one project folder, mostly in prose, and want
AI help without leaving their writing tool.

## Product Purpose

A writing app for Typst, LaTeX, Quarto and Markdown with an AI agent built in. The writer opens a project folder, writes
with a live preview, and asks an agent to draft, rewrite or fix text: from a chat panel,
inline on a selection (Cmd+K), or through autocomplete. Every change the agent makes is
shown as a change to review. Success: the writer trusts the agent with their document
because nothing lands without their say.

## Positioning

- Bring your own agent: connects to any ACP agent (Claude, Codex, Gemini and others from
  the ACP registry) using the writer's own subscription. Model and agent can be switched
  at any time.
- The editor acts as a text field for macOS, so Grammarly and the spellchecker can read and
  change it. (Checked with macOS Accessibility on 23 December 2026; not yet with Grammarly itself.)
- No wait at any length: a key shows at once on page 200.

## Operating Context

- A macOS desktop app. Grammarly works through the Grammarly for Mac app; browser extensions
  do not run in it.
- Live preview comes from tinymist (Typst), the writer's own TeX (LaTeX) and Quarto; the
  app draws Markdown itself. Agents run as local processes with their own logins.
- Agent replies take seconds (inline edits ~5-10 s, autocomplete 3-15 s), so waiting
  states are part of normal use.

## Capabilities and Constraints

- Open a folder; list and edit its text files (.typ, .tex, .qmd, .md, .bib and similar).
- Chat with the agent; stream replies, tool calls and plans; answer permission requests.
- Inline edit on a selection; autocomplete as grey text, Tab to accept, can be turned off.
- Rewrite menu on a selection (Formal, Scientific, Friendly, Standard, Other): the new text
  shows in a small window to replace the selection with or discard.
- Each AI feature picks its model: an ACP agent, an OpenAI- or Anthropic-compatible API, or
  Apple's on-device model (macOS 26). The chat with an API or Apple's model only answers.
- Suggestions: the model checks the open file and mistakes are underlined in red; a click (or
  Cmd+.) shows the fix to apply or dismiss. Off by default; its own model and instructions.
- Smart documents: Markdown with a Comments pane where the preview goes. The writer sets a
  brief and a voice; Ask (Cmd+Alt+M) gets a comment on the paragraph at the cursor, with
  replies and an optional rewrite to accept. Uses the Edits model. Comments live in
  `.quire/smart/<file>.json`; the document stays plain Markdown.
- Reasons and rules: a mark says why it is there (the agent ends its answer with notes, which the
  chat does not show); marks of one kind are decided together; three refusals of a kind offer a
  rule for `writing-rules.md`, which goes to the agent from then on. No reason is ever made up: a
  mark the agent did not explain shows none.
- Track changes: red marks in the text, with a yes and a no in the margin; accept or reject
  each paragraph or all; Cmd+Z takes a decision back; undecided changes
  survive quitting; restore all files
  to before a chat message.
- Agent picker plus the options each agent reports (mode, model, effort, others).
- One open file at a time today; tabs are not built yet.

## Brand Commitments

- The name is Quire. It is set in one place in the editor (`APP_NAME`) and in the app's
  build settings. The open-source project and its repository are Quire Writer
  (`Andesprit/quire-writer`), because other products are called Quire.
- The page is the hero: a sheet for the text, a sheet for the preview, page edges for the
  place in the document, and one bar. This replaced the VS Code layout (activity bar, explorer,
  tabs, status bar) on 23 December 2026, on a branch the owner has still to accept.
- Red has one meaning: an agent changed this, or this needs you. It is never the only sign.
- The default look follows the system: Quire light and dark, grown from the Galley theme. Series,
  Coupon, Slate, VS Code Light and VS Code Dark stay as choices. A look changes colours and
  fonts, never the layout. See [DESIGN.md](DESIGN.md).
- The app icon is a chalk Q on slate, made with Codex. The full-size source is
  `src-tauri/app-icon.png`.

## Evidence on Hand

- `sample/main.typ`: a synthetic sample document with deliberate grammar mistakes, for
  testing. No real users, testimonials or benchmarks exist; do not invent them.

## Product Principles

1. The writer's text comes first: the editor gets the most room and the calmest surface.
2. Nothing changes without review: every agent edit is visible, reversible and attributable.
3. Agent-agnostic: no screen may assume one vendor's agent or model names.
4. Familiar over novel: people who know VS Code or Cursor should feel at home at once.

## Accessibility & Inclusion

The editor must stay a normal editable text surface (spellcheck on) so Grammarly and
system spellcheck work. Keyboard access for every action.
