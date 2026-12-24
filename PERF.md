# Speed

Measured on 23 and 24 December 2026 on the owner's Mac (Apple Silicon, other work running).

## In the real app

A debug build of the app with version 0.3.0 joined, real key presses, a Typst document of 218
pages (414,000 characters, about 100 numbered headings). Load 13 to 20.

| What | Time or size |
|---|---|
| Start until the text shows, small document | 520 to 660 ms |
| Start until the text shows, 218 pages | 680 to 910 ms |
| A key until its letter is in the text | 3 ms median, 14 ms for 95%, 16 ms worst of 40 |
| A key until the next screen draw | 5 ms median, 19 ms worst |
| A key until the preview gets the new page | 124 ms median, 160 ms worst; one new page for each key |
| Memory: the app and its two web views | 100 MB, 130 to 170 MB, 140 to 280 MB |
| Memory: tinymist | 270 MB |
| Memory: page pictures of a 206-page PDF, while scrolling | 81 MB at most |

With the Mac very busy (load 30 to 45) a key takes 9 ms (median) and the preview 170 to 600 ms.

The preview's web view took 3,600 MB before: tinymist's page kept a picture of every page out
of view, and Quire hid them. Now they are not made (`TINYMIST_PARTIAL` in main.rs).

## The key never waits for the preview

The preview runs in processes of its own. The numbers above show it: 3 ms for the letter, 124 ms
for the page, in the same run.

## Typst alone

tinymist driven as the app drives it, 218 pages, quiet Mac, a key until the new page:

| Document | Time |
|---|---|
| Plain | 35 to 85 ms |
| Numbered headings | about 100 ms |
| 100 numbered headings and a table of contents (a thesis) | 110 to 160 ms |
| 1,100 numbered headings and a 22-page table of contents | 250 to 340 ms |

It sends the visible pages only, and skips versions that are already old. What is left is
Typst's own work: it lays the document out up to three times until the page numbers in the
contents are right. A prototype that starts from the last page numbers needs one time and was
1.7 times as fast. It needs our own build of tinymist, so it is not in the app.

## In WebKit, with a stand-in for the Rust side

| What | Before | After |
|---|---|---|
| A key until it is drawn, 200 pages of Markdown (about 430,000 characters after; 490,000 before) | 196 ms median | 4 to 5 ms median, 21 ms worst of 200 |
| A key until the Markdown preview shows it, 43 pages | 1,243 to 1,397 ms | 6 to 30 ms, mostly 10 |
| The same, 200 pages | no answer in 90 s | 11 to 23 ms |
| Controls in view, writing, 1440 px | 40 | 9 |

## Rules that keep it so

- Nothing on a key may read or draw the whole document. The editor draws the lines on screen;
  the colours keep the state at each line's start; the preview reads one block again.
- What must read it all (counting words) waits for a pause that grows with the length.
- The preview is a web view of its own, so its drawing never holds a key.

## Text is never lost: how it was checked

- 3,850 random edits (typing, Enter, Backspace, over selections, near and far from the screen)
  in WebKit in eleven runs, each compared with a plain string: no difference.
- 6,000 random edits to the preview's blocks against a fresh read: no difference.
- 24 steps of the cases that lose text: changes on disk while typing, a deleted file, a full
  disk, closing the window.
- In the real app, with the bytes on the disk compared each time: Windows and mixed line
  endings, a byte order mark, a file that another program saved as not UTF-8, a document over 2 MB, a
  read-only file, a full disk, a file deleted and written again, an agent and a person writing at
  once, quitting from the menu and the Dock, a crash during a write and during typing, 200 files.
