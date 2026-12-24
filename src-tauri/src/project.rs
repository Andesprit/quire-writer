//! The open project and everything the page asks of it: files, changes to review, previews,
//! export, citations and the agent. The page and this side exchange JSON messages through
//! Tauri: `receive` takes the page's, `send` emits ours.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, Stream, StreamExt};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use regex::Regex;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tauri::http::Response;
use tauri::{AppHandle, Emitter, Manager};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::{self, protocol::WebSocketConfig};
use unicode_normalization::UnicodeNormalization;

use crate::agent::{
    apple_problem, chat_plain, check_plain, check_prompt, comment_plain, comment_prompt, complete_plain, complete_prompt, find_agent, EXPLAIN, inline_plain, inline_prompt, registry, stop_chat_plain, Agent, Plain, BRIDGE,
};
use crate::engine;
use crate::history;
#[cfg(windows)]
use crate::ProcessGroup;
use crate::{killpg, lock, NoWindow, SIGKILL, SIGTERM};

const TEXT_EXT: [&str; 14] = ["typ", "tex", "qmd", "md", "bib", "sty", "cls", "yml", "yaml", "toml", "txt", "csv", "json", "xml"];
const MAX_FILE: u64 = 2_000_000; // data; a document may be larger: 2 MB are about 1,000 pages
const MAX_DOCUMENT: u64 = 20_000_000;
/// The writer's rules for the agent, one a line, in the project itself: theirs to read and change.
const RULES: &str = "writing-rules.md";
const DEFAULT_AGENT: &str = "claude-acp";
const TROUBLESHOOTING: &str = "https://andesprit.com/quire-writer/troubleshooting.html";

static APP: OnceLock<AppHandle> = OnceLock::new();
static INBOX: OnceLock<UnboundedSender<Value>> = OnceLock::new();
static WS: LazyLock<Mutex<Workspace>> = LazyLock::new(Mutex::default);

fn ws() -> MutexGuard<'static, Workspace> {
    lock(&WS)
}

#[cfg(test)]
static SENT: Mutex<Vec<Value>> = Mutex::new(Vec::new()); // what the page would hear

/// A message to the page.
pub fn send(msg: Value) {
    #[cfg(test)]
    lock(&SENT).push(msg.clone());
    if let Some(app) = APP.get() {
        let _ = app.emit("message", msg);
    }
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

fn err(e: std::io::Error) -> String {
    // The writer sees this: plain words for the usual cause, not the system's error number.
    match e.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => "Permission denied: it may be read-only, or Quire is not allowed to use it.".into(),
        ErrorKind::NotFound => "It was not found: it may have been moved or deleted.".into(),
        _ => {
            // No "(os error 2)" tail: the number means nothing to a writer.
            let text = e.to_string();
            text.split(" (os error ").next().unwrap_or(&text).to_string()
        }
    }
}

const MAX_IMAGE: u64 = 20_000_000;

/// The picture type of a file name, lower case, or None for anything Quire does not add.
fn image_ext(p: &Path) -> Option<&'static str> {
    let e = p.extension()?.to_str()?.to_ascii_lowercase();
    ["png", "jpg", "jpeg", "gif", "svg", "webp", "pdf"].into_iter().find(|k| *k == e)
}

/// A file name stem with only a-z, 0-9 and "-": accents lose their mark, spaces and the rest become "-".
fn safe_stem(s: &str) -> String {
    let ascii: String = s.nfd().filter(|c| c.is_ascii()).map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let stem = ascii.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if stem.is_empty() { "image".into() } else { stem }
}

/// `target` as written in the document `base` (both project paths): relative to its folder.
fn relative_to(base: &str, target: &str) -> String {
    let mut from: Vec<&str> = base.split('/').collect();
    from.pop();
    let mut to: Vec<&str> = target.split('/').collect();
    while !from.is_empty() && to.len() > 1 && from[0] == to[0] {
        from.remove(0);
        to.remove(0);
    }
    from.iter().map(|_| "..").chain(to).collect::<Vec<_>>().join("/")
}

fn is_text_ext(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| TEXT_EXT.contains(&e))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Lang {
    Typst,
    Latex,
    Quarto,
    Markdown,
    Text,
}

fn lang_of(path: &str) -> Lang {
    match Path::new(path).extension().and_then(|e| e.to_str()) {
        Some("typ") => Lang::Typst,
        Some("tex") => Lang::Latex,
        Some("qmd") => Lang::Quarto,
        Some("md") => Lang::Markdown,
        _ => Lang::Text,
    }
}

/// The language's name, for the agent's instructions.
pub fn language_name(path: &str) -> &'static str {
    match lang_of(path) {
        Lang::Typst => "Typst",
        Lang::Latex => "LaTeX",
        Lang::Quarto => "Quarto",
        Lang::Markdown => "Markdown",
        Lang::Text => "plain text",
    }
}

/// The file as text, with \r\n and \r turned into \n as the editor's text field does anyway,
/// and without a byte order mark at the start: an invisible mark that makes WebKit measure the
/// whole text field again on every key, three times slower in a long chapter. A save puts
/// both back (`as_in_file`).
fn read_text(p: &Path) -> Result<String, String> {
    let text = String::from_utf8(fs::read(p).map_err(err)?).map_err(|_| format!("{} is not UTF-8 text.", p.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.into() })
}

/// Like Python's Path.resolve(): an absolute path with symlinks followed in the parts that exist.
fn resolve(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in std::path::absolute(p).unwrap_or(p.into()).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => {
                out.push(c);
                if let Ok(real) = out.canonicalize() {
                    out = real;
                }
            }
        }
    }
    out
}

// Labels: <name> defines one; @name, ref(<name>), link(<name>) and show <name> use it.
static LABEL: LazyLock<Regex> = LazyLock::new(|| re(r"(\(\s*|,\s*|show\s+)?<([\w:.-]+)>"));
static REF: LazyLock<Regex> = LazyLock::new(|| re(r"@([\w-]+(?:[:.][\w-]+)*)"));
// Comments, raw text and math, where <...> and @... mean something else.
static HIDDEN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?s)/\*.*?\*/|```.*?```|`[^`\n]*`|\$(?:[^$\\]|\\.)*\$|//[^\n]*"));
// LaTeX: \label{name} defines one; \ref{name}, \cref{a,b} and the like use it. Comments and
// verbatim text hide them.
static TEX_LABEL: LazyLock<Regex> = LazyLock::new(|| re(r"\\label\{([^}]+)\}"));
static TEX_REF: LazyLock<Regex> =
    LazyLock::new(|| re(r"\\(?:[cCvV]ref|ref|eqref|pageref|autoref|nameref|[cC]pageref|labelcref)\*?\{([^}]+)\}"));
static TEX_CITE: LazyLock<Regex> = LazyLock::new(|| re(r"\\(?:[cC]ite\w*|parencite\w*|textcite\w*|autocite\w*|footcite\w*|nocite)\*?(?:\[[^\]]*\]){0,2}\{([^}*]+)\}"));
static TEX_BIBITEM: LazyLock<Regex> = LazyLock::new(|| re(r"\\bibitem(?:\[[^\]]*\])?\{([^}]+)\}"));
static QMD_CROSS: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:fig|tbl|sec|eq|lst|thm|lem|cor|prp|cnj|def|exm|exr)-"));
static TEX_HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?s)\\begin\{(?:verbatim|lstlisting|minted|comment)\*?\}.*?\\end\{(?:verbatim|lstlisting|minted|comment)\*?\}|%[^\n]*")
});
// Quarto: {#fig-name} after a heading, figure or table, or "#| label: fig-name" in a code
// chunk, defines one; @fig-name uses it. Comments and code hide them.
static QMD_LABEL: LazyLock<Regex> = LazyLock::new(|| re(r"\{(?:[^}\n]*\s)?#([A-Za-z][\w:.-]*)"));
static CHUNK_LABEL: LazyLock<Regex> = LazyLock::new(|| re(r#"^\s*#\|\s*label:\s*["']?([\w:.-]+)"#));
static MD_HIDDEN: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)<!--.*?-->|```.*?```|~~~.*?~~~|`[^`\n]*`"));

/// The regex crate has no look-behind, so it is checked here: a match that starts right after
/// `before` does not count, and the search goes on one character later.
fn find_not_after<'t>(r: &Regex, text: &'t str, mut pos: usize, before: impl Fn(char, &str) -> bool) -> Vec<regex::Captures<'t>> {
    let mut found = vec![];
    while let Some(c) = r.captures_at(text, pos) {
        let m = c.get(0).unwrap();
        if text[..m.start()].chars().next_back().is_some_and(|b| before(b, m.as_str())) {
            pos = m.start() + 1; // every pattern here starts with an ASCII character
        } else {
            pos = m.end();
            found.push(c);
        }
    }
    found
}

/// Blanks comments, raw text and math, keeping lines and columns.
fn blank_hidden(text: &str, lang: Lang) -> String {
    // Typst: \$ is a dollar sign, and :// is part of a URL. LaTeX: \% is a percent sign.
    let (hidden, skip): (&Regex, fn(char, &str) -> bool) = match lang {
        Lang::Typst => (&HIDDEN, |b, m| (b == '\\' && m.starts_with('$')) || (b == ':' && m.starts_with("//"))),
        Lang::Latex => (&TEX_HIDDEN, |b, m| b == '\\' && m.starts_with('%')),
        _ => (&MD_HIDDEN, |_, _| false),
    };
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for c in find_not_after(hidden, text, 0, skip) {
        let m = c.get(0).unwrap();
        out.push_str(&text[at..m.start()]);
        out.extend(m.as_str().chars().map(|ch| if ch == '\n' { '\n' } else { ' ' }));
        at = m.end();
    }
    out + &text[at..]
}

fn literal(query: &str, case: bool) -> Regex {
    Regex::new(&format!("(?{}u){}", if case { "" } else { "i" }, regex::escape(query))).unwrap()
}

/// The match has no letter, digit or underscore right before or after it.
fn whole_word(content: &str, m: &regex::Match) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    !(content[..m.start()].chars().next_back().is_some_and(is_word) || content[m.end()..].chars().next().is_some_and(is_word))
}

/// `text` with every match `search` would find replaced by `with`, and how many there were.
/// Line endings stay as they are.
fn replace_all(text: &str, query: &str, case: bool, word: bool, with: &str) -> (String, usize) {
    if query.is_empty() {
        return (text.to_string(), 0);
    }
    let (found, mut count) = (literal(query, case), 0);
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let (content, end) = line.strip_suffix('\r').map_or((line, ""), |c| (c, "\r"));
            let (mut out, mut at) = (String::new(), 0);
            for m in found.find_iter(content).filter(|m| !word || whole_word(content, m)) {
                out.push_str(&content[at..m.start()]);
                out.push_str(with);
                at = m.end();
                count += 1;
            }
            out + &content[at..] + end
        })
        .collect();
    (lines.join("\n"), count)
}

/// Where `query` appears in the project's text, one literal match at a time: the file, the
/// 0-based line, the UTF-16 column and length (as the editor counts), and the line around it.
/// `texts` is the editor's text where there is one, so unsaved typing is searched.
fn search(texts: &BTreeMap<String, String>, query: &str, case: bool, word: bool, cap: usize) -> (Vec<Value>, bool) {
    let mut hits = Vec::new();
    if query.is_empty() {
        return (hits, false);
    }
    let found = literal(query, case);
    for (path, text) in texts {
        for (line, content) in text.split('\n').enumerate() {
            let content = content.strip_suffix('\r').unwrap_or(content);
            for m in found.find_iter(content) {
                if word && !whole_word(content, &m) {
                    continue;
                }
                if hits.len() == cap {
                    return (hits, true);
                }
                let before: Vec<char> = content[..m.start()].chars().rev().take(40).collect();
                hits.push(json!({
                    "path": path, "line": line, "col": content[..m.start()].encode_utf16().count(),
                    "len": m.as_str().encode_utf16().count(),
                    "before": before.into_iter().rev().collect::<String>(),
                    "hit": m.as_str(), "after": content[m.end()..].chars().take(100).collect::<String>(),
                }));
            }
        }
    }
    (hits, false)
}

/// A reference in the text: a label use, or (in LaTeX) a citation.
struct Use {
    key: String,
    path: String,
    line: usize,
    col: usize,
    cite: bool,
    prefixed: bool, // Quarto: @fig-x, @sec-x and the like are cross-references, never citations
}

/// Every label defined in the Typst, LaTeX and Quarto files, and every use of a key.
fn scan(texts: &BTreeMap<String, String>) -> (Vec<(String, String, usize, usize)>, Vec<Use>) {
    let (mut found, mut uses) = (vec![], vec![]);
    for (rel, text) in texts {
        let lang = lang_of(rel);
        if !matches!(lang, Lang::Typst | Lang::Latex | Lang::Quarto) {
            continue;
        }
        let blanked = blank_hidden(text, lang);
        for (n, (line, raw)) in blanked.split('\n').zip(text.split('\n')).enumerate() {
            let mut define = |name: &str, at: usize| found.push((name.to_string(), rel.clone(), n, line[..at].chars().count()));
            // `at` is where `names` starts in the line; a comma-separated list is one use per key.
            let mut refs = |names: &str, at: usize, cite: bool| {
                let mut start = at;
                for name in names.split(',') {
                    let key = name.trim();
                    let col = line[..start + name.len() - name.trim_start().len()].chars().count();
                    let prefixed = QMD_CROSS.is_match(key);
                    uses.push(Use { key: key.to_string(), path: rel.clone(), line: n, col, cite, prefixed });
                    start += name.len() + 1;
                }
            };
            if lang == Lang::Latex {
                TEX_LABEL.captures_iter(line).for_each(|c| define(&c[1], c.get(0).unwrap().start()));
                TEX_REF.captures_iter(line).for_each(|c| refs(&c[1], c.get(1).unwrap().start(), false));
                TEX_CITE.captures_iter(line).for_each(|c| refs(&c[1], c.get(1).unwrap().start(), true));
                continue;
            }
            // Not after a letter or a backslash: me@site.org and \@ are not references. In Typst
            // a quote too: "@preview/pkg:1.0" is a package.
            for c in find_not_after(&REF, line, 0, |b, _| b.is_alphanumeric() || b == '_' || b == '\\' || (lang == Lang::Typst && b == '"')) {
                refs(&c[1], c.get(1).unwrap().start(), false);
            }
            if lang == Lang::Quarto {
                QMD_LABEL.captures_iter(line).for_each(|c| define(&c[1], c.get(0).unwrap().start()));
                if let Some(c) = CHUNK_LABEL.captures(raw) {
                    define(&c[1], 0); // inside a code chunk, which `blanked` has emptied
                }
                continue;
            }
            for c in LABEL.captures_iter(line) {
                if c.get(1).is_some() {
                    refs(&c[2], c.get(2).unwrap().start(), false);
                } else {
                    define(&c[2], c.get(0).unwrap().start());
                }
            }
        }
    }
    (found, uses)
}

/// The new text of every file that `edits` (from `rename_edits`) changes.
fn apply_rename(texts: &BTreeMap<String, String>, edits: &[(String, usize, usize)], from: &str, to: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (path, line, col) in edits.iter().rev() {
        let text = out.entry(path.clone()).or_insert_with(|| texts[path].split('\n').map(String::from).collect::<Vec<_>>());
        let at = text[*line].char_indices().nth(*col).unwrap().0;
        text[*line].replace_range(at..at + from.len(), to);
    }
    out.into_iter().map(|(path, lines)| (path, lines.join("\n"))).collect()
}

// Paths in documents. Typst: #include/#import "x", image("x"), bibliography("x"), read("x") and the
// data loaders. LaTeX: \input, \include, \includegraphics, \bibliography, \addbibresource. Markdown
// and Quarto: ![](x), [](x) and the {{< include x >}} shortcode.
static TYPST_PATH: LazyLock<Regex> =
    LazyLock::new(|| re(r#"\b(?:include|import|image|bibliography|read|csv|json|yaml|toml|xml|cbor)\b\s*\(?\s*"([^"\n]+)""#));
static TEX_PATH: LazyLock<Regex> =
    LazyLock::new(|| re(r"\\(include|input|includegraphics|bibliography|addbibresource)\*?(?:\[[^\]]*\])?\{([^}\n]+)\}"));
static MD_PATH: LazyLock<Regex> = LazyLock::new(|| re(r"\]\(\s*<?([^)\s>]+)|\{\{<\s*include\s+([^\s>]+)"));

/// One rewritten path: the file (as named now), the 0-based line, the byte range of the old path in
/// that file's text, and what replaces it.
#[derive(Debug, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
struct LinkEdit {
    file: String,
    line: usize,
    range: (usize, usize),
    text: String,
    manual: bool, // the writer has to change it: the path is percent-encoded, so `text` is the old one
}

/// `p` after moving `old` (a file or folder) to `new`.
fn moved(p: &str, old: &str, new: &str) -> String {
    match p.strip_prefix(old) {
        Some("") => new.into(),
        Some(rest) if rest.starts_with('/') => format!("{new}{rest}"),
        _ => p.into(),
    }
}

/// `dir`/`path` without `.` and `..`; None when it climbs out of the project.
fn join_path(dir: &str, path: &str) -> Option<String> {
    let mut out: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for s in path.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            s => out.push(s),
        }
    }
    Some(out.join("/"))
}

fn ext_of(p: &str) -> &str {
    Path::new(p).extension().and_then(|e| e.to_str()).unwrap_or("")
}

/// Where moving `old` to `new` changes a path written in a document, without writing anything. A path
/// is judged where its file is now (`latex_main` gives the file LaTeX resolves from), and the edit
/// keeps its style: the extension or not, a leading "./", "/" from the project root. A document that
/// moves with the file is covered too: its own paths to files that stay are rewritten. Comments, raw
/// and code are skipped, and paths that match no file in `files` are left alone.
#[cfg_attr(not(test), allow(dead_code))]
fn link_edits(texts: &BTreeMap<String, String>, files: &[String], latex_main: impl Fn(&str) -> String, old: &str, new: &str) -> Vec<LinkEdit> {
    let mut out = vec![];
    for (file, text) in texts {
        let lang = lang_of(file);
        let (re, base) = match lang {
            Lang::Typst => (&*TYPST_PATH, file.clone()),
            Lang::Latex => (&*TEX_PATH, latex_main(file)),
            Lang::Quarto | Lang::Markdown => (&*MD_PATH, file.clone()),
            Lang::Text => continue,
        };
        // Every path in the text: where it starts, what it is, which extension it must have, and the
        // file its folder is counted from.
        let mut found: Vec<(usize, &str, Option<&str>, &str)> = vec![];
        let blank = blank_hidden(text, lang);
        for c in re.captures_iter(&blank) {
            let g = c.iter().skip(1).flatten().last().unwrap(); // the path is the last group that matched
            let (parts, want) = if lang == Lang::Latex {
                let cmd = &c[1];
                (if cmd == "bibliography" { g.as_str().split(',').collect() } else { vec![g.as_str()] }, match cmd { "bibliography" | "addbibresource" => Some("bib"), "input" | "include" => Some("tex"), _ => None })
            } else {
                (vec![g.as_str()], None)
            };
            for part in parts {
                let at = g.start() + (part.as_ptr() as usize - g.as_str().as_ptr() as usize);
                found.push((at + part.len() - part.trim_start().len(), part.trim(), want, &base));
            }
        }
        // "% !TEX root = ../main.tex" is counted from the chapter itself, and is a comment to the above.
        if lang == Lang::Latex {
            if let Some(m) = TEX_ROOT.captures(text) {
                found.push((m.get(1).unwrap().start(), m.get(1).unwrap().as_str(), Some("tex"), file));
            }
        }
        for (start, path, want, base) in found {
            let path = path.split('#').next().unwrap();
            if path.is_empty() || path.contains("://") || path.starts_with("mailto:") {
                continue;
            }
            let (dir, new_dir) = (base.rsplit_once('/').map_or("", |d| d.0), moved(base, old, new));
            let new_dir = new_dir.rsplit_once('/').map_or("", |d| d.0);
            // Markdown writes spaces as %20: the name is looked up as it is on disk, and left for the writer.
            let encoded = lang != Lang::Typst && lang != Lang::Latex && path.contains('%');
            let name = if encoded { unpercent(path) } else { path.to_string() };
            let rooted = name.starts_with('/') && lang == Lang::Typst;
            let Some(target) = join_path(if rooted { "" } else { dir }, &name) else { continue };
            // The file it names: as written, or (LaTeX \input{chapter}) with the extension left off.
            let bare = ext_of(&name).is_empty() || (lang == Lang::Latex && !matches!(ext_of(&name), "tex" | "bib" | "png" | "jpg" | "jpeg" | "pdf" | "eps" | "svg"));
            let real = files.iter().find(|f| **f == target).or_else(|| if bare { files.iter().find(|f| f.rsplit_once('.').is_some_and(|(s, e)| s == target && want.is_none_or(|w| w == e))) } else { None });
            let Some(real) = real else { continue };
            let after = moved(real, old, new);
            if after == *real && new_dir == dir {
                continue;
            }
            let shown = if *real != target && ext_of(&after) == ext_of(real) { after.strip_suffix(&format!(".{}", ext_of(&after))).unwrap_or(&after) } else { &after };
            let mut written = if rooted { format!("/{shown}") } else { relative_to(&join_path(new_dir, "x").unwrap(), shown) };
            if name.starts_with("./") && !written.starts_with("../") && !rooted {
                written.insert_str(0, "./");
            }
            if written != name {
                let line = text[..start].matches('\n').count();
                let manual = encoded;
                out.push(LinkEdit { file: file.clone(), line, range: (start, start + path.len()), text: if manual { path.to_string() } else { written }, manual });
            }
        }
    }
    out
}

static TEX_ROOT: LazyLock<Regex> = LazyLock::new(|| re(r"(?im)^\s*%\s*!TEX\s+root\s*=\s*(\S.*?)\s*$"));

/// `%20` and the like turned back into the characters they stand for.
fn unpercent(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(v)) => (out.push(v), i += 3),
            (c, _) => (out.push(c), i += 1),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

static TYPST_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"^[\w:.-]+$"));
static TEX_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"^[^\s{}%,\\]+$"));
static QMD_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z][\w:.-]*$"));

/// Where renaming the label `from` to `to` changes text: the file, the 0-based line and the
/// UTF-16-free character column of each definition and use (citations are not touched), or a
/// plain reason it cannot be done. Only files of `home`'s language are edited.
fn rename_edits(texts: &BTreeMap<String, String>, home: &str, from: &str, to: &str) -> Result<Vec<(String, usize, usize)>, String> {
    let (defs, uses) = scan(texts);
    let lang = lang_of(home);
    if !defs.iter().any(|d| d.0 == from && lang_of(&d.1) == lang) {
        return Err(format!("There is no label called {from}."));
    }
    let valid = match lang {
        Lang::Latex => &TEX_NAME,
        Lang::Quarto => &QMD_NAME,
        _ => &TYPST_NAME,
    };
    if to == from {
        return Err("That is already its name.".into());
    }
    if !valid.is_match(to) {
        return Err(format!("{to} is not a valid label name here. Use letters, digits, - _ : and . without spaces."));
    }
    if defs.iter().any(|d| d.0 == to && lang_of(&d.1) == lang) {
        return Err(format!("A label called {to} already exists."));
    }
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '-');
    let mut edits = vec![];
    for (name, path, line, col) in &defs {
        if name != from || lang_of(path) != lang {
            continue;
        }
        // The definition's column is where its marker starts (\label{, <, {#): find the name after it.
        let raw: Vec<char> = texts[path].split('\n').nth(*line).unwrap_or("").trim_end_matches('\r').chars().collect();
        let n = from.chars().count();
        let at = (*col..raw.len().saturating_sub(n - 1)).find(|&i| {
            raw[i..i + n].iter().copied().eq(from.chars())
                && i > 0
                && (matches!(raw[i - 1], '{' | '<' | '#' | '"' | '\'') || raw[i - 1].is_whitespace())
                && !raw.get(i + n).is_some_and(|&c| name_char(c))
        });
        edits.extend(at.map(|i| (path.clone(), *line, i)));
    }
    edits.extend(uses.iter().filter(|u| !u.cite && u.key == from && lang_of(&u.path) == lang).map(|u| (u.path.clone(), u.line, u.col)));
    edits.sort();
    edits.dedup();
    Ok(edits)
}

#[cfg(test)]
fn labels(texts: &BTreeMap<String, String>) -> Vec<Value> {
    references(texts).0
}

#[cfg(test)]
fn missing(texts: &BTreeMap<String, String>) -> Vec<Value> {
    references(texts).1
}

/// Every label defined in the Typst, LaTeX and Quarto files with how many times it is used,
/// and the uses that point nowhere.
fn references(texts: &BTreeMap<String, String>) -> (Vec<Value>, Vec<Value>, Vec<String>) {
    let (found, uses) = scan(texts);
    let bib = bib_keys(texts);
    let nowhere = missing_of(texts, &found, &uses, &bib);
    let mut count = HashMap::<&str, u64>::new();
    uses.iter().filter(|u| !u.cite).for_each(|u| *count.entry(&u.key).or_default() += 1);
    let labels = found
        .into_iter()
        .map(|(name, path, line, col)| {
            let refs = count.get(name.as_str()).copied().unwrap_or(0);
            json!({"name": name, "path": path, "line": line, "col": col, "refs": refs})
        })
        .collect();
    (labels, nowhere, bib.into_iter().map(String::from).collect())
}

/// Every citation key the project defines, in a .bib file or a \bibitem, sorted and without repeats.
fn bib_keys(texts: &BTreeMap<String, String>) -> BTreeSet<&str> {
    texts
        .iter()
        .filter(|(rel, _)| rel.ends_with(".bib"))
        .flat_map(|(_, t)| BIB_KEY.captures_iter(t).map(|c| c.get(1).unwrap().as_str()))
        .chain(texts.values().flat_map(|t| TEX_BIBITEM.captures_iter(t).map(|c| c.get(1).unwrap().as_str())))
        .collect()
}

/// Uses that match no label and no bibliography entry, each with its file, line and column.
/// A citation is judged only when a .bib file (or \bibitem) gives keys to judge it by, and a
/// Typst or Quarto @key that could be a citation only when no bibliography is declared that
/// this cannot read (a .yml, a .json), so a miss is never a guess.
fn missing_of(texts: &BTreeMap<String, String>, defs: &[(String, String, usize, usize)], uses: &[Use], bib: &BTreeSet<&str>) -> Vec<Value> {
    let defs: HashSet<&str> = defs.iter().map(|d| d.0.as_str()).collect();
    let unreadable = bib.is_empty() && texts.iter().any(|(rel, t)| !rel.ends_with(".bib") && t.contains("bibliography"));
    uses.iter()
        .filter(|u| !defs.contains(u.key.as_str()) && !bib.contains(u.key.as_str()))
        .filter(|u| match lang_of(&u.path) {
            Lang::Latex => !u.cite || !bib.is_empty(),
            Lang::Quarto => u.prefixed || !bib.is_empty(),
            _ => !unreadable,
        })
        .map(|u| json!({"kind": if u.cite || (lang_of(&u.path) == Lang::Quarto && !u.prefixed) { "cite" } else { "ref" }, "key": u.key, "path": u.path, "line": u.line, "col": u.col}))
        .collect()
}

// Citations. arXiv gives every paper a DOI, so both go through doi.org.
static ARXIV: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^(?:arxiv:\s*|https?://arxiv\.org/(?:abs|pdf)/)?(\d{4}\.\d{4,5}|[a-z-]+(?:\.[a-z]{2})?/\d{7})(?:v\d+)?(?:\.pdf)?$")
});
static BIB_KEY: LazyLock<Regex> = LazyLock::new(|| re(r"@\w+\s*\{\s*([^,\s]+)\s*,"));

fn doi_of(ident: &str) -> Result<String, String> {
    let s = ident.trim();
    if let Some(m) = ARXIV.captures(s) {
        return Ok(format!("10.48550/arXiv.{}", &m[1]));
    }
    let doi = re(r"(?i)^(?:https?://(?:dx\.)?doi\.org/|doi:\s*)").replace(s, "");
    if re(r"^10\.\d{4,9}/\S+$").is_match(&doi) {
        return Ok(doi.into());
    }
    Err(format!("{s} is not a DOI or an arXiv ID."))
}

/// A key like lecun2015. The registries' own keys can be whole URLs, which @ cannot use.
fn cite_key(entry: &str, taken: &HashSet<String>) -> String {
    let author = re(r"(?i)\bauthor\s*=\s*\{((?:[^{}]|\{[^{}]*\})*)\}").captures(entry);
    let first = author.as_ref().map_or("", |a| a.get(1).unwrap().as_str()).split(" and ").next().unwrap_or("");
    let last = if first.contains(',') { first.split(',').next().unwrap_or("") } else { first.split_whitespace().last().unwrap_or("") };
    let last: String = re(r"\\.|[{}]").replace_all(last, "").nfkd().collect(); // {\"u} and ü both become u
    let year = re(r"(?i)\byear\s*=\s*\{?\s*(\d{4})").captures(entry).map_or(String::new(), |y| y[1].to_string());
    let letters: String = last.to_lowercase().chars().filter(char::is_ascii_lowercase).collect();
    let base = if letters.is_empty() { "ref".to_string() } else { letters } + &year;
    let mut key = base.clone();
    for c in 'a'..='z' {
        if !taken.contains(&key) {
            break;
        }
        key = format!("{base}{c}");
    }
    key
}

/// Like Python's urllib.parse.quote: everything but letters, digits and _.-~/ as %XX.
fn quote(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// curl ships with macOS, so the app needs no TLS code of its own.
async fn fetch_bibtex(doi: &str) -> Result<String, String> {
    let url = format!("https://doi.org/{}", quote(doi));
    let accept = "Accept: application/x-bibtex; charset=utf-8";
    let out = Command::new("curl").no_window()
        .args(["-sS", "-L", "--max-time", "20", "-H", accept, "-w", "\n%{http_code}", &url])
        .output()
        .await
        .map_err(|e| format!("Could not run curl: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let why = why.trim().split_once(") ").map_or(why.trim(), |(_, w)| w); // drop "curl: (6) "
        return Err(format!("Could not reach doi.org ({why}). Check your internet connection."));
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let (body, code) = body.rsplit_once('\n').unwrap_or(("", &body));
    match code {
        c if c.starts_with('2') => Ok(body.into()),
        "404" => Err(format!("No paper found for {doi}.")),
        c => Err(format!("doi.org answered {c} for {doi}.")),
    }
}

/// The open folder. Every change made outside the editor (by the agent, or any other
/// program) becomes a change the writer reviews.
#[derive(Default)]
pub struct Workspace {
    root: Option<PathBuf>,
    known: BTreeMap<String, String>,    // last content the editor and disk agreed on
    baseline: BTreeMap<String, String>, // content before unreviewed changes
    operations: Vec<Operation>,         // the last few multi-file changes the writer can undo
    next_operation: u64,
    turn: u64,
    checkpoints: BTreeMap<u64, BTreeMap<String, Option<String>>>, // turn -> {path: content before it}
    watcher: Option<(RecommendedWatcher, JoinHandle<()>)>,
    preview_proc: Option<Child>,
    control: Option<UnboundedSender<String>>, // tinymist's editor connection
    shadowed: BTreeSet<String>,               // files tinymist reads from the editor's text, not the disk
    preview_shown: bool,
    preview_id: u64, // which preview is the current one
    asked: u64,      // the newest preview the page asked for: an older request that finishes later must not replace it
    built: Option<Built>,
    typed_text: BTreeMap<String, String>,
    typed_generation: u64,
    diagnostic_tx: Option<tokio::sync::watch::Sender<DiagnosticInput>>,
    gone: BTreeMap<String, (String, Option<String>)>, // files deleted while open here: text and review baseline, should they come back
    waiting_kept: u64,        // what `keep_waiting` wrote last
    history: Option<PathBuf>, // where earlier versions of files are kept: the app's data folder, never the project
}

/// A rename or replace across files: per file the text before and after, and the review baseline
/// it had before, so one undo can put every untouched file back.
struct Operation {
    id: u64,
    renamed: Option<(String, String)>, // a rename this operation includes: the files are named as after it
    files: BTreeMap<String, (String, String, Option<String>)>,
}

const UNDOABLE: usize = 5;

#[derive(Clone)]
struct DiagnosticInput {
    root: PathBuf,
    main: PathBuf,
    text: BTreeMap<String, String>,
    generation: u64,
}

/// One compile at a time; changes during a compile replace the pending text, not queue it.
async fn diagnose(mut rx: tokio::sync::watch::Receiver<DiagnosticInput>) {
    loop {
        let input = rx.borrow_and_update().clone();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(300)) => {},
            changed = rx.changed() => { if changed.is_err() { break } else { continue } },
        }
        if rx.has_changed().unwrap_or(true) { continue }
        let snapshot = input.clone();
        let result = tokio::task::spawn_blocking(move || {
            // Match exports' stack allowance for deeply nested Typst documents.
            std::thread::Builder::new().stack_size(32 << 20).spawn(move || {
                engine::diagnostics(&snapshot.main, &snapshot.root, &snapshot.text)
            }).map_err(|e| e.to_string())?.join().map_err(|_| "Typst stopped while checking this document.".to_string())?
        }).await;
        if !rx.has_changed().unwrap_or(true) {
            let errors = result.ok().and_then(Result::ok).unwrap_or_else(|| vec![json!({
                "path": null, "line": 0, "col": 0, "end_line": 0, "end_col": 0,
                "message": "Quire could not check this document. Try reopening the project.", "hints": []
            })]);
            let w = ws();
            if w.root.as_ref() == Some(&input.root) && !rx.has_changed().unwrap_or(true) {
                send(json!({"type": "diagnostics", "root": page(&input.root),
                    "main": page(input.main.strip_prefix(&input.root).unwrap()),
                    "generation": input.generation, "diagnostics": errors}));
            }
        }
        if rx.changed().await.is_err() { break }
    }
}

/// A preview the app builds itself on every change: the document as the export makes it,
/// as PDF, Word or a web page. The file built, where its output goes, and whether a build runs.
struct Built {
    main: String,
    out: PathBuf,
    to: &'static str, // "pdf", "docx" or "html"
    running: bool,
    again: bool, // something changed during the compile: run once more
    id: u64,
}

/// Move (or drop, when `to` is None) every key at or under `rel`.
fn move_keys<V>(d: &mut BTreeMap<String, V>, rel: &str, to: Option<&str>) {
    let under = format!("{rel}/");
    let keys: Vec<String> = d.keys().filter(|k| *k == rel || k.starts_with(&under)).cloned().collect();
    for k in keys {
        let v = d.remove(&k).unwrap();
        if let Some(to) = to {
            d.insert(format!("{to}{}", &k[rel.len()..]), v);
        }
    }
}

/// Hidden files and folders, and node_modules: not listed, not tracked, not served.
fn skipped(rel: &Path) -> bool {
    rel.components().any(|c| {
        let name = c.as_os_str().to_string_lossy();
        name.starts_with('.') || name == "node_modules"
    })
}

/// Every file and folder under `dir`, without the skipped ones.
fn walk(root: &Path, dir: &Path, files: &mut Vec<String>, dirs: &mut Vec<String>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if skipped(Path::new(&e.file_name())) || quarto_output(&p) {
            continue;
        }
        let rel = page(p.strip_prefix(root).unwrap_or(&p));
        if !p.is_dir() {
            // The tree lists the documents Quire opens, not every file the folder holds.
            if !cfg!(windows) || is_text_ext(Path::new(&e.file_name())) {
                files.push(rel);
            }
        } else {
            dirs.push(rel);
            if !e.file_type().is_ok_and(|t| t.is_symlink()) {
                walk(root, &p, files, dirs); // like os.walk: a link to a folder is not entered
            }
        }
    }
}

impl Workspace {
    /// Keeps `old`, the text a write is about to replace, as an earlier version of `rel`. `force`:
    /// not routine typing, so it is kept even right after another version.
    fn keep(&self, rel: &str, old: &str, force: bool) {
        self.keep_as(rel, old, force, false)
    }

    /// `outside`: an agent or another program wrote the text, so it counts against a separate, smaller allowance.
    fn keep_as(&self, rel: &str, old: &str, force: bool, outside: bool) {
        if let (Some(base), Some(root)) = (&self.history, &self.root) {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            history::record(base, &page(root), rel, old, now, force, outside);
        }
    }

    /// The history of `rel` (a file, or a folder and all in it) follows it to `to`.
    fn keep_moved(&self, rel: &str, to: &str) {
        let under = format!("{rel}/");
        if let (Some(base), Some(root)) = (&self.history, &self.root) {
            for k in self.known.keys().filter(|k| *k == rel || k.starts_with(&under)) {
                history::moved(base, &page(root), k, &moved(k, rel, to));
            }
        }
    }

    /// Where the changes that wait for review are kept: one file per project, beside the history.
    fn waiting_file(&self) -> Option<PathBuf> {
        Some(self.history.as_ref()?.join(history::slot(&page(self.root.as_ref()?), "")).with_extension("review.json"))
    }

    /// The changes that waited when this folder was last open. A file that is gone or is back to
    /// its old text has nothing to review.
    fn waiting(&self) -> Option<BTreeMap<String, String>> {
        let mut kept: BTreeMap<String, String> = serde_json::from_slice(&fs::read(self.waiting_file()?).ok()?).ok()?;
        kept.retain(|rel, base| self.known.get(rel).is_some_and(|now| now != base));
        Some(kept)
    }

    /// Keep the texts before the unreviewed changes, so quitting does not accept them unseen.
    fn keep_waiting(&mut self) {
        let mut hash = std::hash::DefaultHasher::new();
        self.baseline.hash(&mut hash);
        let now = hash.finish();
        let Some(file) = self.waiting_file().filter(|_| now != self.waiting_kept) else { return };
        let _ = if self.baseline.is_empty() {
            fs::remove_file(file)
        } else {
            fs::create_dir_all(file.parent().unwrap()).and_then(|()| write_safe(&file, &json!(self.baseline).to_string()))
        };
        self.waiting_kept = now;
    }

    /// Earlier versions of `rel`, newest first, with their text.
    fn versions(&self, rel: &str) -> Vec<Value> {
        let (Some(base), Some(root)) = (&self.history, &self.root) else { return vec![] };
        let root = page(root);
        history::list(base, &root, rel).into_iter().filter_map(|at| Some(json!({"at": at, "text": history::read(base, &root, rel, at)?}))).collect()
    }

    fn root(&self) -> Result<&Path, String> {
        self.root.as_deref().ok_or_else(|| "No folder is open.".into())
    }

    fn path(&self, rel: &str) -> Result<PathBuf, String> {
        let root = self.root()?;
        let p = resolve(&root.join(rel));
        if !p.starts_with(root) {
            return Err(format!("Path outside the folder: {rel}")); // never read or write outside the folder
        }
        Ok(p)
    }

    fn is_text(&self, rel: &Path) -> bool {
        is_text_ext(rel) && !skipped(rel)
    }

    fn entries(&self) -> Result<(Vec<String>, Vec<String>), String> {
        let (mut files, mut dirs) = (vec![], vec![]);
        walk(self.root()?, self.root()?, &mut files, &mut dirs);
        files.sort();
        dirs.sort();
        Ok((files, dirs))
    }

    /// The text files whose changes are tracked.
    fn files(&self) -> Result<Vec<String>, String> {
        Ok(self.entries()?.0.into_iter().filter(|f| is_text_ext(Path::new(f))).collect())
    }

    /// Normalize a path from the page, refusing the project folder itself.
    fn norm(&self, rel: &str) -> Result<String, String> {
        let p = self.path(rel)?;
        if p == self.root()? {
            return Err("That is the open folder itself.".into());
        }
        Ok(page(p.strip_prefix(self.root()?).unwrap()))
    }

    fn forget(&mut self, rel: &str, to: Option<&str>) {
        let under = format!("{rel}/");
        let moved: Vec<String> = self.shadowed.iter().filter(|k| *k == rel || k.starts_with(&under)).cloned().collect();
        for k in moved {
            self.unshadow(&k);
        }
        self.typed_text.retain(|path, _| path != rel && !path.starts_with(&under));
        move_keys(&mut self.known, rel, to);
        move_keys(&mut self.baseline, rel, to);
        for d in self.checkpoints.values_mut() {
            move_keys(d, rel, to);
        }
    }

    fn create(&mut self, rel: &str, folder: bool) -> Result<(), String> {
        let rel = self.norm(rel)?;
        let p = self.path(&rel)?;
        if p.exists() {
            return Err(format!("{rel} already exists."));
        }
        if folder {
            fs::create_dir_all(&p).map_err(err)?;
        } else {
            fs::create_dir_all(p.parent().unwrap()).map_err(err)?;
            self.known.insert(rel.clone(), String::new());
            fs::File::create_new(&p).map_err(err)?;
        }
        send(self.state());
        if !folder && is_text_ext(&p) {
            send(json!({"type": "file", "path": rel, "content": "", "baseline": null}));
        }
        Ok(())
    }

    /// A picture the writer dropped (an absolute path) or pasted (bytes) becomes a file in
    /// figures/ under a name that is safe and new; a picture already in the project is only
    /// referenced. Returns the project-relative path and whether a file was written.
    fn import_image(&mut self, from: &str) -> Result<(String, bool), String> {
        let src = Path::new(from);
        let name = src.file_name().and_then(|n| n.to_str()).unwrap_or("that file");
        let ext = image_ext(src).ok_or_else(|| format!("{name} is not a picture Quire can add. Use PNG, JPG, GIF, SVG, WebP or PDF."))?;
        let src = src.canonicalize().map_err(|e| format!("{name} could not be added. {}", err(e)))?;
        if !src.is_file() {
            return Err(format!("{name} is not a file."));
        }
        if let Ok(rel) = src.strip_prefix(self.root()?) {
            return Ok((page(rel), false));
        }
        if fs::metadata(&src).map_err(err)?.len() > MAX_IMAGE {
            return Err(format!("{name} is larger than 20 MB, so it was not added. Shrink it and try again."));
        }
        let bytes = fs::read(&src).map_err(|e| format!("{name} could not be read. {}", err(e)))?;
        let stem = src.file_stem().and_then(|n| n.to_str()).unwrap_or("");
        Ok((self.store_image(stem, ext, &bytes)?, true))
    }

    fn paste_image(&mut self, name: &str, mime: &str, bytes: &[u8]) -> Result<String, String> {
        let ext = match mime {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/svg+xml" => "svg",
            "image/webp" => "webp",
            "application/pdf" => "pdf",
            _ => return Err("That is not a picture Quire can add. Use PNG, JPG, GIF, SVG, WebP or PDF.".into()),
        };
        if bytes.len() as u64 > MAX_IMAGE {
            return Err("That picture is larger than 20 MB, so it was not added. Shrink it and try again.".into());
        }
        let stem = Path::new(name).file_stem().and_then(|n| n.to_str()).unwrap_or("");
        self.store_image(stem, ext, bytes)
    }

    /// Writes figures/<stem>.<ext>, or <stem>-2 and so on; never over an existing file.
    fn store_image(&mut self, stem: &str, ext: &str, bytes: &[u8]) -> Result<String, String> {
        let dir = self.path("figures")?;
        fs::create_dir_all(&dir).map_err(|e| format!("The figures folder could not be made. {}", err(e)))?;
        let stem = safe_stem(stem);
        for n in 1.. {
            let file = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") };
            let path = dir.join(&file);
            match fs::File::create_new(&path) {
                Ok(mut f) => {
                    if let Err(e) = std::io::Write::write_all(&mut f, bytes) {
                        let _ = fs::remove_file(&path);
                        return Err(format!("{file} could not be saved. {}", err(e)));
                    }
                    send(self.state());
                    return Ok(format!("figures/{file}"));
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("{file} could not be saved. {}", err(e))),
            }
        }
        unreachable!()
    }

    /// The page's answer to a dropped or pasted picture. `rel` is the path as the open document
    /// writes it: Typst, Markdown and Quarto read paths from their own folder, LaTeX from the
    /// folder of the main file the build starts at.
    fn image_reply(&self, req: &Value, open: &str, added: Result<(String, bool), String>) -> Value {
        match added {
            Ok((path, copied)) => {
                let base = if lang_of(open) == Lang::Latex { self.latex_main(open) } else { open.to_string() };
                json!({"type": "image_added", "req": req, "path": path, "rel": relative_to(&base, &path), "copied": copied})
            }
            Err(error) => json!({"type": "image_added", "req": req, "error": error}),
        }
    }

    /// The answer to the Figure button once the chooser closed: no choice is a Cancel, which
    /// changes nothing and is not an error; a choice is imported like a dropped picture.
    fn picked_image(&mut self, req: &Value, open: &str, choice: Option<String>) -> Value {
        match choice {
            None => json!({"type": "image_added", "req": req, "cancelled": true}),
            Some(from) => {
                let added = self.import_image(&from);
                self.image_reply(req, open, added)
            }
        }
    }

    /// Moves `old` to `new` and the paths in documents that pointed at it along (see `link_edits`),
    /// as one operation `undo_operation` reverses. A document that cannot be updated (typed text, or
    /// changed on disk) is left as it is, and listed in the answer. Returns the answer for the page.
    fn rename(&mut self, old: &str, new: &str, req: &Value) -> Result<(), String> {
        let (old, new) = (self.norm(old)?, self.norm(new)?);
        let (src, dst) = (self.path(&old)?, self.path(&new)?);
        if !src.exists() {
            return Err(format!("{old} does not exist."));
        }
        if dst.exists() {
            return Err(format!("{new} already exists."));
        }
        if dst.starts_with(&src) {
            return Err("A folder cannot be moved inside itself.".into());
        }
        let edits = link_edits(&self.known, &self.entries()?.0, |f| self.latex_main(f), &old, &new);
        let (mut texts, mut left, mut links) = (BTreeMap::<String, String>::new(), vec![], 0);
        for e in edits.iter().rev() {
            let busy = self.read(&e.file).as_ref() != self.known.get(&e.file) || self.typed_text.get(&e.file).is_some_and(|t| Some(t) != self.known.get(&e.file));
            if e.manual || busy {
                left.push((e.file.clone(), e.line));
                continue;
            }
            texts.entry(e.file.clone()).or_insert_with(|| self.known[&e.file].clone()).replace_range(e.range.0..e.range.1, &e.text);
            links += 1;
        }
        let mut written: Vec<&String> = vec![];
        for (path, text) in &texts {
            if let Err(e) = write_safe(&self.path(path)?, text) {
                for p in written {
                    let _ = write_safe(&self.path(p)?, &self.known[p]);
                }
                return Err(format!("{path} was not changed: {} Nothing was renamed.", err(e)));
            }
            written.push(path);
        }
        let moved_on = fs::create_dir_all(dst.parent().unwrap()).and_then(|()| fs::rename(&src, &dst));
        if let Err(e) = moved_on {
            for p in written {
                let _ = write_safe(&self.path(p)?, &self.known[p]);
            }
            return Err(err(e));
        }
        self.keep_moved(&old, &new);
        self.move_sides(&old, &new)?;
        self.forget(&old, Some(&new));
        let texts: BTreeMap<String, String> = texts.into_iter().map(|(p, t)| (moved(&p, &old, &new), t)).collect();
        let op = if texts.is_empty() { None } else { Some(self.record(&texts, Some((old.clone(), new.clone())))) };
        let mut left: Vec<String> = left.into_iter().rev().map(|(f, line)| format!("{}:{}", moved(&f, &old, &new), line + 1)).collect();
        left.dedup();
        send(json!({"type": "renamed", "req": req, "from": old, "to": new, "links": links, "files": texts.len(), "op": op, "paths": texts.keys().collect::<Vec<_>>(), "skipped": left}));
        for (path, text) in texts {
            self.external(&path, text);
        }
        send(self.state());
        Ok(())
    }

    /// A Smart document's comments go with it.
    fn move_sides(&self, old: &str, new: &str) -> Result<(), String> {
        for (from, to) in self.sides(old)?.into_iter().zip(self.sides(new)?) {
            if from.exists() && !to.exists() {
                fs::create_dir_all(to.parent().unwrap()).map_err(err)?;
                fs::rename(&from, &to).map_err(err)?;
            }
        }
        Ok(())
    }

    fn delete(&mut self, rel: &str) -> Result<(), String> {
        let rel = self.norm(rel)?;
        let p = self.path(&rel)?;
        if !p.exists() {
            return Err(format!("{rel} does not exist."));
        }
        trash(&p)?; // the Trash, not a permanent delete: the writer can get it back
        for side in self.sides(&rel)? {
            if side.exists() {
                trash(&side)?;
            }
        }
        self.forget(&rel, None);
        send(json!({"type": "deleted", "path": rel}));
        send(self.state());
        Ok(())
    }

    /// The side file of a Smart document (a file), or the folder of the side files of the
    /// documents in a folder.
    fn sides(&self, rel: &str) -> Result<[PathBuf; 2], String> {
        let root = self.root()?;
        Ok([side_path(root, rel), root.join(".quire/smart").join(rel)])
    }

    /// A Smart document's side file, None for any other file. A broken one counts as missing.
    fn read_side(&self, rel: &str) -> Option<Value> {
        let rel = self.norm(rel).ok()?;
        serde_json::from_str(&fs::read_to_string(side_path(self.root().ok()?, &rel)).ok()?).ok()
    }

    fn save_side(&self, rel: &str, data: &Value) -> Result<(), String> {
        let rel = self.norm(rel)?;
        write_side(&side_path(self.root()?, &rel), data)
    }

    /// `search` over the editor's text where it has one, else what editor and disk agree on;
/// `open` is the file open in the editor with its text right now.
    fn find(&self, query: &str, case: bool, word: bool, cap: usize, open: Option<(&str, &str)>) -> (Vec<Value>, bool) {
        let mut texts = self.known.clone();
        texts.extend(self.typed_text.clone());
        if let Some((path, text)) = open.filter(|(path, _)| texts.contains_key(*path)) {
            texts.insert(path.into(), text.into()); // the page's buffer, which may be newer than the last "typed"
        }
        search(&texts, query, case, word, cap)
    }

    fn read(&self, rel: &str) -> Option<String> {
        let p = self.path(rel).ok()?;
        let most = if lang_of(rel) == Lang::Text { MAX_FILE } else { MAX_DOCUMENT };
        // A file open here is read whatever its size: it may have grown while the writer worked.
        if p.metadata().ok()?.len() > most && !self.known.contains_key(rel) {
            return None;
        }
        read_text(&p).ok()
    }

    fn open(&mut self, root: &str) -> Result<(), String> {
        let expanded = match root.strip_prefix('~') {
            Some(rest) => format!("{}{rest}", std::env::var("HOME").unwrap_or_default()),
            None => root.into(),
        };
        let dir = resolve(Path::new(&expanded));
        if !dir.is_dir() {
            return Err(format!("Not a folder: {root}"));
        }
        self.root = Some(dir.clone());
        if self.history.is_none() {
            self.history = APP.get().and_then(|a| a.path().app_data_dir().ok()).map(|d| d.join("history"));
        }
        self.typed_text.clear();
        self.gone.clear();
        self.known.clear();
        for rel in self.files()? {
            finish_write(&dir.join(rel));
        }
        self.known = self.files()?.into_iter().filter_map(|rel| Some((rel.clone(), self.read(&rel)?))).collect();
        self.baseline = self.waiting().unwrap_or_default();
        self.waiting_kept = 0;
        self.checkpoints.clear(); // `turn` goes on counting: the chat keeps the old folder's turns
        self.stop_preview(); // it shows a file from the previous folder
        if let Some((_, task)) = self.watcher.take() {
            task.abort();
        }
        self.watcher = Some(watch(dir.clone())?);
        if let Some(main) = self.known.keys().find(|p| p.ends_with(".typ")) {
            let main = dir.join(main);
            tokio::task::spawn_blocking(move || engine::warm(&main, &dir));
        }
        send(self.state());
        Ok(())
    }

    fn state(&self) -> Value {
        let (files, dirs) = self.entries().unwrap_or_default();
        let (labels, missing, cites) = references(&self.known);
        json!({
            "type": "folder",
            "root": self.root.as_ref().map(|r| page(r)),
            "files": files,
            "dirs": dirs,
            "changed": self.baseline.keys().collect::<Vec<_>>(),
            "labels": labels,
            "missing": missing,
            "cites": cites,
        })
    }

    /// The writer's own rules as the agent hears them, or "".
    fn rules(&self) -> String {
        let text = self.path(RULES).ok().and_then(|p| read_text(&p).ok()).unwrap_or_default();
        let rules: Vec<&str> = text.lines().map(str::trim).filter(|l| l.starts_with(['-', '*'])).collect();
        // ponytail: the first 4,000 characters; nobody writes more rules than that.
        let rules: String = rules.join("\n").chars().take(4000).collect();
        if rules.is_empty() { rules } else { format!("The writer's own rules. Follow them in every change:\n{rules}\n\n") }
    }

    fn add_rule(&mut self, rule: &str) -> Result<(), String> {
        let p = self.path(RULES)?;
        let mut text = if p.exists() {
            read_text(&p)?
        } else {
            "# Writing rules\n\nYour agent gets the list below before it changes your text. Change or delete any line.\n\n".into()
        };
        let line = format!("- {}", rule.lines().next().unwrap_or("").trim());
        if text.lines().any(|l| l.trim() == line) {
            return Ok(());
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text += &format!("{line}\n");
        write_safe(&p, &text).map_err(err)?;
        // The writer asked for it: not a change to review.
        self.known.insert(RULES.into(), text.clone());
        send(json!({"type": "file_changed", "path": RULES, "content": text, "baseline": self.baseline.get(RULES)}));
        send(self.state());
        Ok(())
    }

    /// Whether the disk now has `content`.
    fn save(&mut self, rel: &str, content: &str, baseline: Option<String>) -> Result<bool, String> {
        let p = self.path(rel)?;
        let disk = match read_text(&p) {
            Ok(text) => Some(text),
            Err(_) if !p.exists() => None, // new, or deleted by someone else: the writer's text puts it back
            // There is a file, but not one Quire can show: never write over what the writer has not seen.
            Err(e) => {
                let why = if e.ends_with("not UTF-8 text.") { "Another program saved it, and not as UTF-8 text." } else { e.as_str() };
                return Err(format!("{why} Quire left that file as it is. Rename or move it, then try again"));
            }
        };
        if let Some(disk) = &disk {
            if self.known.get(rel).is_some_and(|k| k != disk) {
                // Someone else wrote the file since we last looked: keep their
                // version and show it as a change instead of overwriting it.
                self.external(rel, disk.clone());
                return Ok(false);
            }
        }
        // The same text: no write, so the watcher and the LaTeX preview stay quiet.
        if disk.as_deref() != Some(content) {
            if let Some(old) = &disk {
                self.keep(rel, old, false);
            }
            fs::create_dir_all(p.parent().unwrap()).map_err(err)?; // put back after its folder went too
            write_safe(&p, content).map_err(err)?;
        }
        self.known.insert(rel.into(), content.into());
        self.set_baseline(rel, Some(content), baseline);
        Ok(true)
    }

    fn set_baseline(&mut self, rel: &str, content: Option<&str>, baseline: Option<String>) {
        let had = self.baseline.contains_key(rel);
        match baseline {
            Some(b) if Some(b.as_str()) != content => self.baseline.insert(rel.into(), b),
            _ => self.baseline.remove(rel),
        };
        if had != self.baseline.contains_key(rel) {
            send(self.state()); // the explorer's and the tab's "to review" marks
        }
    }

    fn external(&mut self, rel: &str, new: String) {
        // Deleted and written again (git, a sync service): compared with what it was, not all new.
        if let Some((text, base)) = self.gone.remove(rel).filter(|_| !self.known.contains_key(rel)) {
            self.known.insert(rel.into(), text.clone());
            if let Some(base) = base {
                self.baseline.insert(rel.into(), base);
            }
            if text == new {
                let base = self.baseline.get(rel);
                send(json!({"type": "file_changed", "path": rel, "content": new, "baseline": base}));
                return;
            }
        }
        let old = self.known.get(rel).cloned();
        if old.as_ref() == Some(&new) {
            return;
        }
        self.unshadow(rel);
        if let Some(old) = &old {
            self.keep_as(rel, old, true, true);
        }
        self.known.insert(rel.into(), new.clone());
        let base = self.baseline.entry(rel.into()).or_insert_with(|| old.clone().unwrap_or_default()).clone();
        if self.turn > 0 {
            // First change to this file in this turn: remember how it was.
            self.checkpoints.entry(self.turn).or_default().entry(rel.into()).or_insert(old);
        }
        send(json!({"type": "file_changed", "path": rel, "content": new, "baseline": base}));
    }

    /// `rel` (a file, or a folder and all in it) was deleted or moved away by someone else.
    /// Restore can bring it back.
    fn gone(&mut self, rel: &str) {
        let under = format!("{rel}/");
        let files: Vec<String> = self.known.keys().filter(|k| *k == rel || k.starts_with(&under)).cloned().collect();
        for f in files {
            self.unshadow(&f);
            let old = self.known.remove(&f);
            let base = self.baseline.remove(&f);
            if let Some(old) = &old {
                self.keep(&f, old, true);
                self.gone.insert(f.clone(), (old.clone(), base));
            }
            if self.turn > 0 {
                self.checkpoints.entry(self.turn).or_default().entry(f.clone()).or_insert(old);
            }
            send(json!({"type": "file_changed", "path": f, "content": "", "baseline": null, "deleted": true}));
        }
    }

    /// Renames the label `from` to `to` in the files of `home`'s language. All or nothing:
    /// a file whose disk text is not what the editor knows stops the whole rename.
    fn rename_label(&mut self, home: &str, from: &str, to: &str) -> Result<(usize, usize), String> {
        let edits = rename_edits(&self.known, home, from, to)?;
        let new = apply_rename(&self.known, &edits, from, to);
        for path in new.keys() {
            if self.read(path).as_ref() != self.known.get(path) {
                return Err(format!("{path} changed on disk; open it and try again."));
            }
            if self.typed_text.get(path).is_some_and(|t| Some(t) != self.known.get(path)) {
                return Err(format!("{path} has changes that are not saved yet; save it and try again."));
            }
        }
        let files = self.write_all(new, "renamed")?;
        Ok((files, edits.len()))
    }

    /// Writes `new` to disk, all or nothing, shows the changes for review and remembers them
    /// as an operation `undo_operation` can reverse. Returns the number of files.
    fn write_all(&mut self, new: BTreeMap<String, String>, verb: &str) -> Result<usize, String> {
        let mut done: Vec<String> = vec![];
        for (path, text) in &new {
            if let Err(e) = write_safe(&self.path(path)?, text) {
                for p in &done {
                    let _ = write_safe(&self.path(p)?, &self.known[p]);
                }
                return Err(format!("{path} was not changed: {} Nothing was {verb}.", err(e)));
            }
            done.push(path.clone());
        }
        self.record(&new, None);
        for (path, text) in new {
            self.external(&path, text);
        }
        send(self.state());
        Ok(done.len())
    }

    /// Remembers that `new` (path to text) is about to replace what the files hold now, and returns
    /// the operation's number.
    fn record(&mut self, new: &BTreeMap<String, String>, renamed: Option<(String, String)>) -> u64 {
        let files = new.iter().map(|(path, text)| (path.clone(), (self.known[path].clone(), text.clone(), self.baseline.get(path).cloned()))).collect();
        self.next_operation += 1;
        self.operations.push(Operation { id: self.next_operation, renamed, files });
        if self.operations.len() > UNDOABLE {
            self.operations.remove(0);
        }
        self.next_operation
    }

    /// Puts back the files `id` changed that nobody has changed since (on disk, in the editor or
    /// by typing). Returns the files restored and the files left as they are. If none can be
    /// restored nothing is written. Each operation can be undone once.
    fn undo_operation(&mut self, id: u64) -> Result<(Vec<String>, Vec<String>), String> {
        let Some(at) = self.operations.iter().position(|o| o.id == id) else {
            return Err("That change was already undone, or is too old to undo.".into());
        };
        if let Some((old, new)) = self.operations[at].renamed.clone() {
            return self.undo_rename(at, &old, &new);
        }
        let files = &self.operations[at].files;
        let (mut back, mut skipped) = (vec![], vec![]);
        for (path, (_, after, _)) in files {
            let same = self.known.get(path) == Some(after) && self.read(path).as_ref() == Some(after) && self.typed_text.get(path).is_none_or(|t| t == after);
            if same { back.push(path.clone()) } else { skipped.push(path.clone()) }
        }
        if back.is_empty() {
            return Err(format!("Nothing was undone: {} changed since. Your text is as you left it.", skipped.join(", ")));
        }
        let mut done: Vec<&String> = vec![];
        for path in &back {
            if let Err(e) = write_safe(&self.path(path)?, &files[path].0) {
                for p in done {
                    let _ = write_safe(&self.path(p)?, &files[p].1);
                }
                return Err(format!("{path} was not restored: {} Nothing was undone.", err(e)));
            }
            done.push(path);
        }
        let op = self.operations.remove(at);
        for path in &back {
            let (before, _, prior) = &op.files[path];
            self.unshadow(path);
            if let Some(now) = self.known.get(path) {
                self.keep(path, now, true);
            }
            self.known.insert(path.clone(), before.clone());
            self.set_baseline(path, Some(before), prior.clone());
            let base = self.baseline.get(path);
            send(json!({"type": "file_changed", "path": path, "content": before, "baseline": base}));
        }
        send(self.state());
        Ok((back, skipped))
    }

    /// Undoes a rename and its path updates together, or nothing: the old name must be free, and no
    /// file the operation changed may differ from what it left.
    fn undo_rename(&mut self, at: usize, old: &str, new: &str) -> Result<(Vec<String>, Vec<String>), String> {
        let files = self.operations[at].files.clone();
        let changed: Vec<&String> = files.iter().filter(|(p, (_, after, _))| !(self.known.get(*p) == Some(after) && self.read(p).as_ref() == Some(after) && self.typed_text.get(*p).is_none_or(|t| t == after))).map(|f| f.0).collect();
        if !changed.is_empty() {
            return Err(format!("Nothing was undone: {} changed since. Your text is as you left it.", changed.into_iter().cloned().collect::<Vec<_>>().join(", ")));
        }
        let (src, dst) = (self.path(new)?, self.path(old)?);
        if !src.exists() || dst.exists() {
            return Err(format!("Nothing was undone: {new} was moved again, or {old} exists now."));
        }
        let mut done: Vec<&String> = vec![];
        for (path, (before, _, _)) in &files {
            if let Err(e) = write_safe(&self.path(path)?, before) {
                for p in done {
                    let _ = write_safe(&self.path(p)?, &files[p].1);
                }
                return Err(format!("{path} was not restored: {} Nothing was undone.", err(e)));
            }
            done.push(path);
        }
        let moved_back = fs::create_dir_all(dst.parent().unwrap()).and_then(|()| fs::rename(&src, &dst));
        if let Err(e) = moved_back {
            for p in done {
                let _ = write_safe(&self.path(p)?, &files[p].1);
            }
            return Err(err(e));
        }
        self.operations.remove(at);
        self.keep_moved(new, old);
        self.move_sides(new, old)?;
        self.forget(new, Some(old));
        send(json!({"type": "renamed", "from": new, "to": old}));
        let mut back = vec![];
        for (path, (before, _, prior)) in files {
            let path = moved(&path, new, old);
            self.unshadow(&path);
            if let Some(now) = self.known.get(&path) {
                self.keep(&path, now, true);
            }
            self.known.insert(path.clone(), before.clone());
            self.set_baseline(&path, Some(&before), prior);
            let base = self.baseline.get(&path);
            send(json!({"type": "file_changed", "path": path, "content": before, "baseline": base}));
            back.push(path);
        }
        send(self.state());
        Ok((back, vec![]))
    }

    /// Replaces `query` by `with` in the files of `expected`, the matches per file the writer was
    /// shown: if a file no longer gives exactly that many, nothing is written. All or nothing,
    /// like `rename_label`. Returns the files and places changed.
    fn replace_in_project(&mut self, query: &str, case: bool, word: bool, with: &str, expected: &[(String, usize)]) -> Result<(usize, usize), String> {
        if expected.is_empty() {
            return Err(format!("\"{query}\" was not found. Nothing was replaced."));
        }
        let mut new = BTreeMap::new();
        for (path, count) in expected {
            let (replaced, n) = replace_all(self.known.get(path).map_or("", String::as_str), query, case, word, with);
            if n == 0 || n != *count {
                return Err(format!("{path} changed since you searched. Search again, then replace. Nothing was replaced."));
            }
            new.insert(path.clone(), replaced);
        }
        for path in new.keys() {
            if self.read(path).as_ref() != self.known.get(path) {
                return Err(format!("{path} changed on disk; open it and try again. Nothing was replaced."));
            }
            if self.typed_text.get(path).is_some_and(|t| Some(t) != self.known.get(path)) {
                return Err(format!("{path} has changes that are not saved yet; save it and try again. Nothing was replaced."));
            }
        }
        let files = self.write_all(new, "replaced")?;
        Ok((files, expected.iter().map(|c| c.1).sum()))
    }

    /// Returns whether the built preview (LaTeX's PDF, Word) should build again.
    fn changed_on_disk(&mut self, root: &Path, paths: BTreeSet<PathBuf>) -> bool {
        if self.root.as_deref() != Some(root) {
            return false; // the watcher of a folder that is no longer open
        }
        // A file the writer already has stays theirs, even with the name Quarto would use.
        let known = |p: &Path| p.strip_prefix(root).is_ok_and(|rel| self.known.contains_key(&*page(rel)));
        let paths: BTreeSet<PathBuf> = paths.into_iter().filter(|p| known(p) || !quarto_output(p)).collect();
        if paths.is_empty() {
            return false;
        }
        let build = self.built.is_some() && paths.iter().any(|p| p.strip_prefix(root).is_ok_and(|rel| !skipped(rel)));
        for p in paths {
            let Ok(rel) = p.strip_prefix(root) else { continue };
            if !p.exists() {
                self.gone(&page(rel));
            } else if p.is_file() && self.is_text(rel) {
                let rel = page(rel);
                if let Some(new) = self.read(&rel) {
                    self.external(&rel, new);
                }
            }
        }
        if let Some(tx) = &self.diagnostic_tx {
            let main = page(tx.borrow().main.strip_prefix(root).unwrap());
            let _ = self.queue_diagnostics(&main, self.typed_generation);
        }
        send(self.state());
        build
    }

    /// Stop whatever preview runs for the one the page asked for as `asked`, unless it has asked
    /// for another since. Returns the id the new preview gets.
    fn start_preview(&mut self, asked: u64) -> Option<u64> {
        (asked == self.asked).then(|| self.stop_preview())
    }

    /// Stop whatever preview runs. Returns the id the next preview gets.
    fn stop_preview(&mut self) -> u64 {
        if let Some(p) = self.preview_proc.take() {
            if let Some(pid) = p.id() {
                killpg(pid as i32, SIGTERM); // Quarto runs helpers of its own
            }
        }
        (self.control, self.preview_shown, self.built) = (None, false, None);
        self.shadowed.clear();
        self.diagnostic_tx = None;
        self.preview_id += 1;
        self.preview_id
    }

    /// The whole document `rel` belongs to, as the preview and export show it: Typst's
    /// main.typ, LaTeX's main file, or else the file itself.
    fn main_of(&self, rel: &str) -> String {
        match lang_of(rel) {
            Lang::Typst if self.known.contains_key("main.typ") => "main.typ".into(),
            Lang::Latex => self.latex_main(rel),
            _ => rel.to_string(),
        }
    }

    /// The file LaTeX compiles: the one a "% !TEX root = ..." line names, the file itself
    /// when it has \documentclass, or else main.tex or another file that has one.
    fn latex_main(&self, rel: &str) -> String {
        let text = self.known.get(rel).map_or("", String::as_str);
        if let Some(m) = re(r"(?im)^\s*%\s*!TEX\s+root\s*=\s*(.+?)\s*$").captures(text) {
            if let Ok(main) = self.norm(&Path::new(rel).parent().unwrap_or(Path::new("")).join(&m[1]).to_string_lossy()) {
                return main;
            }
        }
        let is_main = |t: &str| t.contains("\\documentclass");
        if is_main(text) {
            return rel.into();
        }
        let mut mains = self.known.iter().filter(|(p, t)| p.ends_with(".tex") && is_main(t)).map(|(p, _)| p);
        if self.known.get("main.tex").is_some_and(|t| is_main(t)) { "main.tex".into() } else { mains.next().map_or(rel.into(), Clone::clone) }
    }

    /// Put every file the agent touched back to how it was before `turn`.
    fn restore(&mut self, turn: u64) -> Result<(), String> {
        let mut before = BTreeMap::new();
        let turns: Vec<u64> = self.checkpoints.range(turn..).map(|(t, _)| *t).rev().collect();
        for t in turns {
            before.extend(self.checkpoints.remove(&t).unwrap()); // earlier turns win
        }
        for (rel, old) in before {
            let p = self.path(&rel)?;
            match &old {
                None => {
                    // The agent created it.
                    if let Some(now) = self.known.get(&rel) {
                        self.keep(&rel, now, true);
                    }
                    self.known.remove(&rel);
                    self.baseline.remove(&rel);
                    match fs::remove_file(&p) {
                        Err(e) if e.kind() != ErrorKind::NotFound => return Err(err(e)),
                        _ => {}
                    }
                }
                Some(text) => {
                    fs::create_dir_all(p.parent().unwrap()).map_err(err)?; // moved away with its folder
                    if let Some(now) = self.known.get(&rel) {
                        self.keep(&rel, now, true);
                    }
                    write_safe(&p, text).map_err(err)?;
                    self.known.insert(rel.clone(), text.clone());
                    // Changes from earlier turns that wait for review still do.
                    let earlier = self.baseline.get(&rel).cloned();
                    self.set_baseline(&rel, Some(text), earlier);
                }
            }
            let deleted = old.is_none();
            let base = self.baseline.get(&rel);
            send(json!({"type": "file_changed", "path": rel, "content": old.unwrap_or_default(), "baseline": base, "deleted": deleted}));
        }
        send(self.state());
        Ok(())
    }

    fn scroll_preview(&self, rel: &str, line: &Value, col: &Value) -> Result<(), String> {
        // Only once the preview has drawn: before that tinymist has nothing to scroll, and in
        // testing a scroll during loading once left the preview blank.
        if let (Some(control), true) = (&self.control, self.preview_shown) {
            let file = self.path(rel)?.to_string_lossy().into_owned();
            let _ = control.send(json!({"event": "panelScrollTo", "filepath": file, "line": line, "character": col}).to_string());
        }
        Ok(())
    }

    /// The editor's text of a Typst file: the live preview shows it as typed, before auto save
    /// writes it, and keeps showing it until the file changes on disk some other way.
    fn typed(&mut self, rel: &str, content: &str) -> Result<(), String> {
        let file = self.path(rel)?.to_string_lossy().into_owned();
        self.typed_text.insert(rel.into(), content.into());
        if let Some(control) = &self.control {
            let _ = control.send(json!({"event": "updateMemoryFiles", "files": {file: content}}).to_string());
            self.shadowed.insert(rel.into());
        }
        Ok(())
    }

    fn queue_diagnostics(&mut self, main: &str, generation: u64) -> Result<(), String> {
        self.typed_generation = generation;
        if lang_of(main) != Lang::Typst { return Ok(()) }
        let input = DiagnosticInput { root: self.root()?.into(), main: self.path(main)?, text: self.typed_text.clone(), generation };
        if let Some(tx) = &self.diagnostic_tx {
            tx.send_replace(input);
        } else {
            let (tx, rx) = tokio::sync::watch::channel(input);
            self.diagnostic_tx = Some(tx);
            tokio::spawn(diagnose(rx));
        }
        Ok(())
    }

    /// The live preview reads `rel` from the disk again.
    fn unshadow(&mut self, rel: &str) {
        self.typed_text.remove(rel);
        if !self.shadowed.remove(rel) {
            return;
        }
        if let (Some(control), Ok(file)) = (&self.control, self.path(rel)) {
            let _ = control.send(json!({"event": "removeMemoryFiles", "files": [file.to_string_lossy()]}).to_string());
        }
    }

    /// The .bib file new citations from `from` go to, and whether a file in its language
    /// names it: #bibliography(...), \bibliography{...} or "bibliography:" in YAML.
    fn bib_file(&self, from: &str) -> Result<(String, bool), String> {
        let lang = lang_of(from);
        let (bibliography, same_kind) = match lang {
            Lang::Typst => (re(r#"bibliography\(\s*\(?\s*"([^"]+\.bib)""#), &["typ"][..]),
            Lang::Latex => (re(r"\\(?:bibliography|addbibresource)\{([^},]+)"), &["tex"][..]),
            _ => (re(r#"(?m)^\s*bibliography:\s*(?:\n\s*-\s*)?["']?([^"'\s]+\.bib)"#), &["qmd", "md", "yml", "yaml"][..]),
        };
        let kind = |rel: &str| Path::new(rel).extension().and_then(|e| e.to_str()).is_some_and(|e| same_kind.contains(&e));
        for (rel, text) in self.known.iter().filter(|(rel, _)| kind(rel)) {
            if let Some(m) = bibliography.captures(text) {
                let file = m[1].trim();
                let file = if file.ends_with(".bib") { file.to_string() } else { format!("{file}.bib") }; // \bibliography{refs}
                let name = match file.strip_prefix('/') {
                    Some(from_root) => from_root.into(),
                    None => Path::new(rel).parent().unwrap_or(Path::new("")).join(&file).to_string_lossy().into_owned(),
                };
                return Ok((self.norm(&name)?, true));
            }
        }
        Ok((self.files()?.into_iter().find(|f| f.ends_with(".bib")).unwrap_or_else(|| "refs.bib".into()), false))
    }
}

#[cfg(not(test))]
fn trash(p: &Path) -> Result<(), String> {
    trash::delete(p).map_err(|e| e.to_string())
}

#[cfg(test)]
static TRASHED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[cfg(test)]
fn trash(p: &Path) -> Result<(), String> {
    lock(&TRASHED).push(p.into()); // keep the real Trash out of the test
    Ok(())
}

fn watch(root: PathBuf) -> Result<(RecommendedWatcher, JoinHandle<()>), String> {
    let (tx, mut rx) = unbounded_channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        for p in e.map(|e| e.paths).unwrap_or_default() {
            let _ = tx.send(p);
        }
    })
    .map_err(|e| e.to_string())?;
    watcher.watch(&root, RecursiveMode::Recursive).map_err(|e| e.to_string())?;
    let task = tokio::spawn(async move {
        while let Some(first) = rx.recv().await {
            // Take changes in groups: until 50 ms pass with none, or 150 ms in all.
            let mut paths = BTreeSet::from([first]);
            let end = Instant::now() + Duration::from_millis(150);
            let wait = || end.saturating_duration_since(Instant::now()).min(Duration::from_millis(50));
            while let Ok(Some(p)) = tokio::time::timeout(wait(), rx.recv()).await {
                paths.insert(p);
            }
            let (here, missing): (BTreeSet<_>, BTreeSet<_>) = paths.into_iter().partition(|p| p.exists());
            // git and sync services delete a file and write it again: gone is what is still gone a moment later.
            for (paths, wait) in [(here, 0), (missing, 400)] {
                if paths.is_empty() {
                    continue;
                }
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let build = {
                    let mut w = ws();
                    let build = w.changed_on_disk(&root, paths);
                    w.keep_waiting();
                    build
                };
                if build {
                    compile();
                }
            }
        }
    });
    Ok((watcher, task))
}

fn free_port() -> Result<u16, String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(err)?;
    Ok(listener.local_addr().map_err(err)?.port())
}

/// The address of one of the app's own preview pages (see `protocol`). WebView2 has no
/// custom schemes: on Windows the app's protocol is a localhost site of its own, and
/// `quire://localhost` would be an address nothing there knows how to open.
fn our(page: &str) -> String {
    if cfg!(windows) {
        format!("http://quire.localhost/{page}")
    } else {
        format!("quire://localhost/{page}")
    }
}

/// The document as `to` shows it: "pdf", "docx" or "html". Typst's PDF, Quarto's and
/// Markdown's HTML are live views; the rest are the export, built again on every change.
/// `asked` numbers the page's requests (see `start`).
async fn preview(rel: &str, to: &str, asked: u64) -> Result<(), String> {
    match (lang_of(rel), to) {
        (Lang::Text, _) => Ok(()),
        (Lang::Typst, "pdf") => typst_preview(rel, asked).await,
        (Lang::Quarto, "html") => quarto_preview(rel, asked).await,
        (Lang::Markdown, "html") => {
            // Drawn by the page itself from the text in the editor: no program to run.
            if ws().start_preview(asked).is_some() {
                send(json!({"type": "preview", "path": rel, "kind": "markdown", "url": our("markdown.html")}));
            }
            Ok(())
        }
        (_, "pdf") => built_preview(rel, "pdf", asked),
        (_, "docx") => built_preview(rel, "docx", asked),
        (_, "html") => built_preview(rel, "html", asked),
        _ => Err(format!("Quire cannot preview as .{to}.")),
    }
}

async fn typst_preview(rel: &str, asked: u64) -> Result<(), String> {
    let (file, root, id) = {
        let mut w = ws();
        let Some(id) = w.start_preview(asked) else { return Ok(()) };
        (w.path(rel)?, w.root()?.to_path_buf(), id)
    };
    let (port, data, control) = (free_port()?, free_port()?, free_port()?);
    // tinymist opens three servers, two on fixed default ports; give each its own free
    // port so two previews (two copies of the app) can run at once.
    let hosts = [("--host", port), ("--data-plane-host", data), ("--control-plane-host", control)];
    let child = Command::new("tinymist").no_window()
        .arg("preview")
        .arg(&file)
        .arg("--root")
        .arg(&root)
        .args(hosts.iter().flat_map(|(flag, port)| [flag.to_string(), format!("127.0.0.1:{port}")]))
        // Only the pages in view are drawn again on a change: on a 57-page paper an edit shows
        // in 0.18 s instead of 1.3 s. WebKit needs the help of TINYMIST_PARTIAL (main.rs).
        .args(["--partial-rendering", "true"])
        .arg("--no-open")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| if e.kind() == ErrorKind::NotFound { "Live preview needs tinymist: brew install tinymist".into() } else { err(e) })?;
    keep_preview(child, id);
    let (mut connection, mut listening) = (None, false);
    for _ in 0..250 {
        if ws().preview_id != id {
            return Ok(()); // another preview replaced this one
        }
        // Wait until it listens, about 0.1 s after it starts. Then the editor connection: clicks
        // in the preview come in, "show this line" goes out. tinymist takes one, and quits when
        // it gets a ping, which tungstenite never sends on its own.
        listening = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok();
        if listening {
            let config = WebSocketConfig::default().max_message_size(None).max_frame_size(None);
            let url = format!("ws://127.0.0.1:{control}");
            if let Ok((stream, _)) = tokio_tungstenite::connect_async_with_config(url, Some(config), false).await {
                connection = Some(stream);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if !listening {
        return Err(format!("tinymist could not show a preview of {rel}."));
    }
    if let Some(stream) = connection {
        let (mut sink, incoming) = stream.split();
        let (tx, mut rx) = unbounded_channel::<String>();
        {
            let mut w = ws();
            if w.preview_id == id {
                w.control = Some(tx);
            }
        }
        tokio::spawn(async move {
            while let Some(text) = rx.recv().await {
                if sink.send(tungstenite::Message::text(text)).await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(follow(incoming));
    }
    send(json!({"type": "preview", "path": rel, "kind": "live", "url": format!("http://127.0.0.1:{port}")}));
    Ok(())
}

/// Keep the preview's process, unless another preview started meanwhile.
fn keep_preview(child: Child, id: u64) {
    let mut w = ws();
    if w.preview_id == id {
        w.preview_proc = Some(child);
    } else if let Some(pid) = child.id() {
        killpg(pid as i32, SIGTERM);
    }
}

/// The document exported as `to` ("pdf", "docx" or "html"), built again on every change.
fn built_preview(rel: &str, to: &'static str, asked: u64) -> Result<(), String> {
    let mut w = ws();
    if asked != w.asked {
        return Ok(()); // the page asked for another preview since
    }
    let main = w.main_of(rel);
    let message = json!({"type": "preview", "path": main, "kind": to, "url": our(&format!("{to}.html"))});
    if w.built.as_ref().is_some_and(|b| b.main == main && b.to == to) {
        send(message); // a chapter of the document already shown
        return Ok(());
    }
    let id = w.stop_preview();
    // Build files go outside the folder: the writer's project stays clean, and the watcher
    // does not see them (they would start the next compile).
    let file = w.path(&main)?;
    let out = std::env::temp_dir().join(format!("quire-{to}-{:x}", hash(&file)));
    w.built = Some(Built { main, out, to, running: false, again: false, id });
    drop(w);
    send(message);
    compile();
    Ok(())
}

fn hash(p: &Path) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    p.hash(&mut h);
    h.finish()
}

/// Build the preview now, or once more after the build that is running.
fn compile() {
    let (file, root, bib, out, to, id) = {
        let mut w = ws();
        let Some(b) = &mut w.built else { return };
        if b.running {
            b.again = true;
            return;
        }
        let (main, out, to, id) = (b.main.clone(), b.out.clone(), b.to, b.id);
        let bib = w.bib_file(&main).ok().filter(|(_, linked)| *linked).and_then(|(b, _)| w.path(&b).ok());
        let (Ok(file), Ok(root)) = (w.path(&main), w.root().map(Path::to_path_buf)) else { return };
        if let Some(b) = &mut w.built {
            b.running = true; // only once a build really starts: it is what clears this again
        }
        (file, root, bib, out, to, id)
    };
    tokio::spawn(async move {
        loop {
            send(json!({"type": "build", "running": true}));
            let (generation, sources) = {
                let w = ws();
                (w.typed_generation, w.known.iter().filter(|(p, _)| p.ends_with(".tex")).map(|(p, s)| (p.clone(), s.clone())).collect::<BTreeMap<_, _>>())
            };
            let result = convert(&file, &root, to, bib.clone(), &out).await;
            let mut w = ws();
            if w.built.as_ref().is_some_and(|b| b.id == id && !b.again) && w.typed_generation == generation {
                let mut message = json!({"type": "build", "ok": result.is_ok(), "root": page(&root),
                    "main": page(file.strip_prefix(&root).unwrap()), "generation": generation, "sources": sources});
                if lang_of(&page(&file)) == Lang::Latex {
                    message["diagnostics"] = json!(result.as_ref().err().map_or_else(Vec::new, |log| latex_diagnostics(log, &file, &root)));
                }
                if let Err(log) = result { message["log"] = log.into(); }
                send(message);
            }
            match &mut w.built {
                Some(l) if l.id == id && l.again => l.again = false,
                Some(l) if l.id == id => {
                    l.running = false;
                    break;
                }
                _ => break,
            }
        }
    });
}

/// The page splits and joins paths with "/", and shows their parts: what crosses to it from
/// Windows' own "\" arrives as "/". (Rust reads both the same way, so what comes back needs
/// no change.)
fn page(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn on_path(program: &str) -> bool {
    // Windows runs npx as npx.cmd and node as node.exe: what the terminal finds, PATHEXT
    // spells out. A name alone finds nothing there.
    let names: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .map(|ext| format!("{program}{ext}"))
            .collect()
    } else {
        vec![program.into()]
    };
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|dir| names.iter().any(|n| dir.join(n).is_file())))
}

/// Whether the agent can answer once it starts. Some sign in first — an env var, or a
/// credentials file their setup stores under the config directory. An agent we don't know
/// how to ask counts as signed in: it says so itself when it is not.
fn signed_in(agent: &Agent) -> bool {
    let (env_key, dir, field) = match agent.id.as_str() {
        // glm-acp-agent reads its key the way its credentials.js writes it.
        "glm-acp-agent" => ("Z_AI_API_KEY", "glm-acp-agent", "z_ai_api_key"),
        _ => return true,
    };
    if std::env::var_os(env_key).is_some_and(|k| !k.is_empty()) {
        return true;
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
            PathBuf::from(home).join(".config")
        });
    std::fs::read_to_string(config.join(dir).join("credentials.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v[field].as_str().map(|k| !k.is_empty()))
        .unwrap_or(false)
}

/// One line of Check Setup. Status: ok, warn, error, or off (an optional tool that is not
/// installed). Fix: a command that installs what is missing; `runnable` when Quire can run
/// that command for the writer, who then gets a Run button beside Copy. On Windows the fix
/// is a whole install script: `fix_label` is what the row shows of it, as short as the
/// Mac's `brew install` line, while Copy still hands over the script itself.
fn row(id: &str, label: &str, status: &str, detail: String, fix: &str) -> Value {
    // Without Homebrew there is no command to offer: the tool's own site has an installer.
    let site = (cfg!(target_os = "macos") && fix.is_empty() && matches!(status, "error" | "warn" | "off")).then(|| tool_site(id)).flatten();
    let runnable = !fix.is_empty() && (cfg!(target_os = "macos") || cfg!(windows));
    let fix_label = (cfg!(windows) && !fix.is_empty()).then(|| {
        format!("Install {}", match id {
            "node" => "Node.js",
            "uv" => "uv",
            "tectonic" => "Tectonic",
            "quarto" => "Quarto",
            "pandoc" => "Pandoc",
            _ => "tinymist",
        })
    });
    json!({"id": id, "label": label, "status": status, "detail": detail, "fix": fix, "fix_label": fix_label, "runnable": runnable, "site": site})
}

fn tool_site(id: &str) -> Option<&'static str> {
    Some(match id {
        "node" => "nodejs.org",
        "uv" => "docs.astral.sh/uv",
        "tinymist" => "github.com/Myriad-Dreamin/tinymist/releases",
        "tectonic" => "tectonic-typesetting.github.io",
        "quarto" => "quarto.org",
        "pandoc" => "pandoc.org",
        _ => return None,
    })
}

/// The command that installs `what` on this computer. The page runs one back through
/// `run_setup`, which asks here again, so what a Run runs is what the row showed.
async fn install_fix(what: &str) -> String {
    // An old Node is the one fix that upgrades rather than installs.
    let old_node = what == "node" && {
        let out = Command::new("node").arg("--version").no_window().output().await.ok().filter(|o| o.status.success());
        let major = out
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .and_then(|v| v.trim_start_matches('v').split('.').next()?.parse::<u32>().ok());
        major.is_some_and(|m| m < 22)
    };
    if cfg!(target_os = "macos") {
        if !on_path("brew") {
            return String::new();
        }
        match (what, old_node) {
            ("quarto", false) => "brew install --cask quarto".into(),
            (_, true) => format!("brew upgrade {what}"),
            (_, false) => format!("brew install {what}"),
        }
    } else if cfg!(windows) {
        // Where winget is missing (a stock Windows 10), each fix does the whole install
        // itself in PowerShell: download the installer, run it, and for the tools that are a
        // single program, put that program in a folder of its own on the writer's PATH.
        let winget = |id: &str| format!("winget install {id} -e --accept-source-agreements --accept-package-agreements");
        let on_user_path = r#"$d="$env:LOCALAPPDATA\Programs\DIR"; $u=[Environment]::GetEnvironmentVariable('Path','User'); if(($u -split ';') -notcontains $d){[Environment]::SetEnvironmentVariable('Path',"$u;$d",'User')}"#;
        match what {
            "node" if on_path("winget") => winget("OpenJS.NodeJS"),
            "uv" if on_path("winget") => winget("astral-sh.uv"),
            "tinymist" if on_path("winget") => winget("Myriad-Dreamin.Tinymist"),
            "pandoc" if on_path("winget") => winget("JohnMacFarlane.Pandoc"),
            // The newest long-term-support release: the list is newest first.
            "node" => {
                r#"$v=(irm https://nodejs.org/dist/index.json|?{$_.lts}|select -First 1).version; irm "https://nodejs.org/dist/v$v/node-$v-x64.msi" -OutFile "$env:TEMP\node-install.msi"; exit (Start-Process msiexec -ArgumentList '/i',"$env:TEMP\node-install.msi" -Wait -PassThru).ExitCode"#.into()
            }
            "uv" => "irm https://astral.sh/uv/install.ps1|iex".into(),
            // Tinymist and Tectonic are one program each: the zip holds the .exe at its root.
            "tinymist" => {
                format!(r#"$d="$env:LOCALAPPDATA\Programs\tinymist"; irm https://github.com/Myriad-Dreamin/tinymist/releases/latest/download/tinymist-x86_64-pc-windows-msvc.zip -OutFile "$env:TEMP\tinymist-install.zip"; Expand-Archive "$env:TEMP\tinymist-install.zip" $d -Force; {}"#, on_user_path.replace("DIR", "tinymist"))
            }
            "tectonic" => {
                format!(r#"$d="$env:LOCALAPPDATA\Programs\tectonic"; $a=(irm https://api.github.com/repos/tectonic-typesetting/tectonic/releases/latest).assets|?{{$_.name -like '*windows-msvc.zip'}}|select -First 1; irm $a.browser_download_url -OutFile "$env:TEMP\tectonic-install.zip"; Expand-Archive "$env:TEMP\tectonic-install.zip" $d -Force; {}"#, on_user_path.replace("DIR", "tectonic"))
            }
            // Quarto and Pandoc have no winget package and versioned installers: ask the
            // latest release for its .msi, and wait for the installer to be done with it.
            "quarto" => {
                r#"$a=(irm https://api.github.com/repos/quarto-dev/quarto-cli/releases/latest).assets|?{$_.name -like '*-win.msi'}|select -First 1; irm $a.browser_download_url -OutFile "$env:TEMP\quarto-install.msi"; exit (Start-Process msiexec -ArgumentList '/i',"$env:TEMP\quarto-install.msi" -Wait -PassThru).ExitCode"#.into()
            }
            _ => {
                r#"$a=(irm https://api.github.com/repos/jgm/pandoc/releases/latest).assets|?{$_.name -like '*windows-x86_64.msi'}|select -First 1; irm $a.browser_download_url -OutFile "$env:TEMP\pandoc-install.msi"; exit (Start-Process msiexec -ArgumentList '/i',"$env:TEMP\pandoc-install.msi" -Wait -PassThru).ExitCode"#.into()
            }
        }
    } else {
        format!("See the {what} site for how to install it here")
    }
}

/// Check Setup: what the chosen agent needs to start, then the tools each preview and export
/// needs, and which agents can start here. The page adds whether the agent itself runs.
async fn setup() -> Result<Value, String> {
    let agent = find_agent(&BRIDGE.agent_id().unwrap_or(DEFAULT_AGENT.into()))?;
    let mut rows = vec![match agent.program() {
        "npx" => {
            let out = Command::new("node").arg("--version").no_window().output().await.ok().filter(|o| o.status.success());
            let version = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
            let major = version.as_deref().and_then(|v| v.trim_start_matches('v').split('.').next()?.parse::<u32>().ok());
            match (version, major) {
                (Some(v), Some(m)) if m >= 22 => row("node", "Node.js", "ok", v, ""),
                // Agents ask for different versions (Claude 22, Codex 20): 22 serves them all.
                (Some(v), _) => row("node", "Node.js", "warn", format!("{v} is old. Some agents need Node.js 22 or newer."), &install_fix("node").await),
                (None, _) => row("node", "Node.js", "error", format!("Not found. {} starts with npx, which comes with Node.js.", agent.name), &install_fix("node").await),
            }
        }
        "uvx" if on_path("uvx") => row("uv", "uv", "ok", "Found uvx".into(), ""),
        "uvx" => row("uv", "uv", "error", format!("Not found. {} starts with uvx, which comes with uv.", agent.name), &install_fix("uv").await),
        program if on_path(program) => row("agent", &agent.name, "ok", format!("Found {program}"), ""),
        program => row("agent", &agent.name, "error", format!("Not found. Install {} so that {program} is on your PATH.", agent.name), ""),
    }];
    // A starter on the PATH is not the whole story: some agents sign in before they can
    // answer. Say so while the writer is still choosing, with their setup to run right there.
    if !signed_in(&agent) {
        if let Some(fix) = agent.setup_command() {
            rows.push(json!({
                "id": "agent",
                "label": format!("{} API key", agent.name),
                "status": "warn",
                "detail": "Not set. Run the setup to store one, and the agent can answer.",
                "fix": fix,
                "fix_label": cfg!(windows).then(|| format!("Set up {}", agent.name)),
                "runnable": cfg!(windows), // elsewhere the setup runs in the writer's own terminal
            }));
        }
    }
    // The TeX that is already there counts too: MacTeX on the Mac, MiKTeX on Windows.
    let tex = if cfg!(windows) { "Not installed. MiKTeX (miktex.org) works too." } else { "Not installed. MacTeX (tug.org/mactex) works too." };
    let tools: [(&str, &str, &[&str], &str); 4] = [
        ("tinymist", "Typst preview", &["tinymist"], "Not installed."),
        ("tectonic", "LaTeX preview", &["latexmk", "tectonic"], tex),
        ("quarto", "Quarto preview", &["quarto"], "Not installed."),
        ("pandoc", "Word and other exports", &["pandoc", "quarto"], "Not installed. Quarto carries its own."),
    ];
    for (id, label, programs, missing) in tools {
        rows.push(match programs.iter().find(|p| on_path(p)) {
            Some(p) => row(id, label, "ok", format!("Found {p}"), ""),
            None => row(id, label, "off", missing.into(), &install_fix(id).await),
        });
    }
    let log = APP.get().and_then(|a| a.path().app_log_dir().ok()).map(|d| d.join("agent.log"));
    // The agents that can start here: their starter is on this computer, and, where we know
    // how to ask, they are signed in.
    let mut ready: Vec<String> = registry().into_iter().filter(|a| on_path(a.program()) && signed_in(&a)).map(|a| a.name).collect();
    ready.sort_by_key(|name| name.to_lowercase());
    Ok(json!({"type": "setup", "os": std::env::consts::OS, "rows": rows, "log": log, "ready": ready}))
}

/// The one install the page is running: its row id, and the process to stop — its pid, which
/// on unix is also its whole group, where every run is a group of its own.
static SETUP_RUN: Mutex<Option<(String, u32)>> = Mutex::new(None);

/// What the page types to a setup running in the app (an answer to a prompt of its).
#[cfg(windows)]
static SETUP_PTY_IN: Mutex<Option<Box<dyn std::io::Write + Send>>> = Mutex::new(None);

/// Run one of the fixes the page showed: what `install_fix` says for that row, its output
/// streamed back as it happens, then the fresh state of this computer. The agent's own fix
/// (`npx … --setup`) asks the writer questions, so it runs in a terminal of its own — in the
/// app where a terminal can be had, a window where not.
async fn run_setup(id: &str) -> Result<(), String> {
    if lock(&SETUP_RUN).is_some() {
        return Err("An install is already running.".into());
    }
    if id == "agent" {
        // The setup belongs to the agent the page has chosen, or last tried to start: its
        // own command, derived here — the page never sends one.
        let agent = find_agent(&BRIDGE.agent_id().unwrap_or(DEFAULT_AGENT.into()))?;
        let fix = agent.setup_command().ok_or("This agent signs in another way; its own docs say how.")?;
        #[cfg(windows)]
        return run_agent_setup(&fix);
        #[cfg(not(windows))]
        {
            let _ = fix;
            return Err("The agent's setup command runs in a terminal here.".into());
        }
    }
    let command = install_fix(id).await;
    let mut cmd = if cfg!(windows) {
        // TLS 1.2 comes first: PowerShell 5.1 on an unupdated Windows 10 does not offer it
        // alone, and every one of these installs downloads over https.
        let tls = "try{[Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12}catch{};";
        let mut run = Command::new("powershell");
        run.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &format!("{tls}{command}")]);
        run
    } else {
        let mut run = Command::new("sh");
        run.arg("-c").arg(&command);
        run
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).no_window();
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().map_err(err)?;
    *lock(&SETUP_RUN) = Some((id.into(), child.id().unwrap_or(0)));
    let (Some(out), Some(said)) = (child.stdout.take(), child.stderr.take()) else {
        *lock(&SETUP_RUN) = None;
        return Err("Could not read the installer's output.".into());
    };
    let (wait, done) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut child = child;
        let _ = wait.send(child.wait().await.ok());
    });
    let _ = tokio::join!(pump(id.into(), out), pump(id.into(), said));
    let ok = done.await.ok().flatten().map_or(false, |s| s.success());
    *lock(&SETUP_RUN) = None;
    #[cfg(windows)]
    refresh_path().await; // what was installed is on the PATH the registry keeps, not ours
    send(json!({"type": "setup_run_done", "id": id, "ok": ok}));
    let mut found = setup().await?; // so the rows say what is here now
    found["quiet"] = true.into();
    send(found);
    Ok(())
}

/// Stream a run's output to the page, the first 400 lines of it.
async fn pump(id: String, pipe: impl tokio::io::AsyncRead + Unpin) {
    let mut lines = BufReader::new(pipe).lines();
    let mut n = 0;
    while let Ok(Some(line)) = lines.next_line().await {
        n += 1;
        if n > 400 {
            send(json!({"type": "setup_run", "id": id, "text": "… the rest of the output is cut"}));
            return;
        }
        send(json!({"type": "setup_run", "id": id, "text": line}));
    }
}

/// Stop the install that is running, whatever it started too.
fn stop_setup_run() {
    if let Some((_, pid)) = lock(&SETUP_RUN).as_ref() {
        let pid = *pid;
        if pid != 0 {
            killpg(pid as i32, SIGKILL);
        }
    }
}

/// After an install, read the PATH the registry keeps now (machine first, then the writer's
/// own), so what it installed is found without a restart of Quire.
#[cfg(windows)]
pub(crate) async fn refresh_path() {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", "[Environment]::GetEnvironmentVariable('Path','Machine'); [Environment]::GetEnvironmentVariable('Path','User')"])
        .no_window()
        .output()
        .await
        .ok()
        .filter(|o| o.status.success());
    let Some(out) = out else { return };
    let paths = String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(";");
    if !paths.is_empty() {
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.display().to_string())) {
            std::env::set_var("PATH", format!("{dir};{paths}"));
        }
    }
}

/// The agent's setup, run inside the app: a pseudo-terminal gives the setup a console to
/// prompt into, the page shows what it says and passes back what the writer answers.
#[cfg(windows)]
fn run_agent_setup(fix: &str) -> Result<(), String> {
    if let Err(e) = run_agent_setup_pty(fix) {
        // No pseudo-terminal to be had (Windows 10 before 1809, say): the old way.
        send(json!({"type": "setup_run", "id": "agent", "text": format!("Could not run the setup here ({e}); a terminal window opens instead.")}));
        return open_agent_setup(fix);
    }
    Ok(())
}

/// Spawn the agent's setup on a pseudo-terminal and wire it to the page: what the setup
/// prints arrives stripped of terminal codes, what the writer types goes to the setup.
#[cfg(windows)]
fn run_agent_setup_pty(fix: &str) -> Result<(), String> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::io::Read;

    // The same script the window gets — the command verbatim — so nothing of it has to
    // survive being quoted into a command line.
    let script = std::env::temp_dir().join("quire-agent-setup.cmd");
    fs::write(&script, format!("@echo off\r\n{fix}\r\n")).map_err(err)?;

    let portable_pty::PtyPair { master, slave } = native_pty_system()
        .openpty(PtySize { rows: 30, cols: 120, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| e.to_string())?;
    let mut cmd = CommandBuilder::new("cmd");
    cmd.arg("/c");
    cmd.arg(&script);
    let mut child = slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    let pid = child.process_id().unwrap_or(0);
    let mut reader = master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = master.take_writer().map_err(|e| e.to_string())?;
    *lock(&SETUP_PTY_IN) = Some(writer);
    *lock(&SETUP_RUN) = Some(("agent".into(), pid));

    // What the setup says, as it says it. A prompt does not end its line, so these go to
    // the page as pieces, not lines.
    std::thread::spawn(move || {
        let mut strip = VtStrip::default();
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut text = String::new();
                    strip.feed(&buf[..n], &mut text);
                    if !text.is_empty() {
                        send(json!({"type": "setup_run", "id": "agent", "partial": true, "text": text}));
                    }
                }
            }
        }
    });

    // When the setup ends, say so and look at the computer again, the way an install does.
    // The master stays here too: a closed pseudo-console takes its setup down with it.
    tauri::async_runtime::spawn_blocking(move || {
        let _console = master;
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        *lock(&SETUP_PTY_IN) = None;
        if lock(&SETUP_RUN).as_ref().map(|(_, p)| *p) == Some(pid) {
            *lock(&SETUP_RUN) = None;
        }
        send(json!({"type": "setup_run_done", "id": "agent", "ok": ok}));
        tauri::async_runtime::spawn(async move {
            if let Ok(mut found) = setup().await {
                found["quiet"] = true.into();
                send(found);
            }
        });
    });
    Ok(())
}

/// One line the writer typed to the setup running in the app: forward it with the Enter
/// that ends it. Windows' Enter is \r.
#[cfg(windows)]
fn setup_input(text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut into = lock(&SETUP_PTY_IN);
    let Some(say) = into.as_mut() else {
        return Err("Nothing is running to answer.".into());
    };
    say.write_all(text.trim_matches(['\r', '\n']).as_bytes())
        .and_then(|_| say.write_all(b"\r"))
        .and_then(|_| say.flush())
        .map_err(err)
}

/// Strips the codes a terminal would act on, keeping the text: enough for a setup's
/// prompts, not a terminal emulator. Stateful, for a code cut in half by a read.
#[cfg(windows)]
#[derive(Default)]
struct VtStrip {
    esc: bool,     // saw ESC, waiting for what kind of code
    csi: bool,     // inside ESC [ … until its final byte
    string: bool,  // inside OSC/DCS/… until BEL or ESC \
    utf8: Vec<u8>, // the start of a character the last read cut in half
}

#[cfg(windows)]
impl VtStrip {
    fn feed(&mut self, data: &[u8], out: &mut String) {
        let mut bytes = std::mem::take(&mut self.utf8);
        bytes.extend_from_slice(data);
        let mut text: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            i += 1;
            if self.esc {
                self.esc = false;
                match b {
                    b'[' => self.csi = true,
                    b']' | b'P' | b'X' | b'^' | b'_' => self.string = true,
                    0x1b => self.esc = true,
                    _ => {} // any other two-byte code: gone
                }
            } else if self.csi {
                if (0x40..=0x7e).contains(&b) {
                    self.csi = false; // the final byte ended it; parameters went before it
                }
            } else if self.string {
                match b {
                    0x07 => self.string = false,
                    0x1b => {
                        self.string = false;
                        self.esc = true; // ESC \ ends it; the \ is eaten as a two-byte code
                    }
                    _ => {}
                }
            } else {
                match b {
                    0x1b => self.esc = true,
                    b'\r' => {
                        if bytes.get(i) == Some(&b'\n') {
                            i += 1;
                            text.push(b'\n');
                        } // a lone \r redraws the line (a spinner, say): dropped
                    }
                    b'\n' | b'\t' => text.push(b),
                    0x00..=0x08 | 0x0b..=0x1f | 0x7f => {} // BEL, backspace and friends: gone
                    _ => text.push(b),
                }
            }
        }
        // Decode what gathered, keeping an unfinished character for the next read.
        match std::str::from_utf8(&text) {
            Ok(said) => out.push_str(said),
            Err(e) => {
                out.push_str(std::str::from_utf8(&text[..e.valid_up_to()]).unwrap_or(""));
                if e.error_len().is_none() {
                    self.utf8 = text[e.valid_up_to()..].to_vec(); // cut in half, not broken
                }
            }
        }
    }
}

/// The agent's `--setup` asks the writer questions (an API key, say), and when no terminal
/// can be had in the app, it runs in a console window of its own, left open to read after.
#[cfg(windows)]
fn open_agent_setup(fix: &str) -> Result<(), String> {
    let script = std::env::temp_dir().join("quire-agent-setup.cmd");
    fs::write(&script, format!("@echo off\r\n{fix}\r\necho.\r\npause\r\n")).map_err(err)?;
    // The path goes as its own argument, unquoted: `start` reads the first quoted word as the
    // window title, and quotes inside an argument get escaped once more on the way over.
    Command::new("cmd").arg("/c").arg("start").arg("Agent setup").arg(&script).no_window().spawn().map_err(err)?;
    send(json!({"type": "setup_run", "id": "agent", "text": "A terminal window opened: finish the setup there, then come back."}));
    send(json!({"type": "setup_run_done", "id": "agent", "ok": true, "external": true}));
    Ok(())
}

/// TeX is run from the main file's directory. Accept only locations inside the project.
/// The `l.N` line TeX prints after an error shows the text it stopped at. It is read only between this
/// location line and the next one, so a line number is never matched with another file's error.
fn latex_diagnostics(log: &str, main: &Path, root: &Path) -> Vec<Value> {
    static LOCATION: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^(?:error:\s*)?(.+?\.(?:tex|sty|cls)):(\d+):\s*(.+)$"));
    static CONTEXT: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^l\.(\d+) ?(.*)$"));
    static COMMAND: LazyLock<Regex> = LazyLock::new(|| re(r"(\\[A-Za-z@]+)\s*$"));
    static MISSING: LazyLock<Regex> = LazyLock::new(|| re(r"File [`'](.+?)' not found"));
    let mut seen = BTreeSet::new();
    let found: Vec<_> = LOCATION.captures_iter(log).collect();
    found.iter().enumerate().filter_map(|(i, c)| {
        let file = resolve(&main.parent()?.join(c[1].trim()));
        let path = page(file.strip_prefix(root).ok()?);
        let line = c[2].parse::<usize>().ok()?.checked_sub(1)?;
        if !seen.insert((path.clone(), line)) { return None }
        let after = c.get(0)?.end();
        let until = found.get(i + 1).and_then(|n| n.get(0)).map_or(log.len(), |m| m.start());
        let context = CONTEXT.captures_iter(&log[after..until.max(after)]).find(|x| x[1].parse() == Ok(line + 1)).map(|x| x[2].to_string());
        let raw = c[3].trim().trim_end_matches('.');
        let mut extra = json!({});
        let (message, hint) = if let Some(m) = MISSING.captures(raw) {
            extra["file"] = json!(&m[1]);
            (format!("The file {} was not found.", &m[1]), "Check the file name, or choose the file it should be.".to_string())
        } else if raw == "Undefined control sequence" {
            match context.as_deref().and_then(|t| COMMAND.captures(t)) {
                Some(m) => {
                    extra["command"] = json!(&m[1]);
                    (format!("Unknown command {}.", &m[1]), "Check the command's spelling and whether its package is loaded.".to_string())
                }
                None => ("Unknown LaTeX command.".into(), "Check the command's spelling and whether its package is loaded.".to_string()),
            }
        } else {
            let (m, h) = match raw {
                "Missing $ inserted" => ("Math needs matching $ signs.", "Check that each math expression starts and ends with $."),
                "Missing } inserted" => ("A closing brace is missing.", "Check the braces near this line."),
                other => (other, "Check this line and the code just before it; Show log has the compiler's details."),
            };
            (m.to_string(), h.to_string())
        };
        let mut d = json!({"path": path, "line": line, "col": 0, "end_line": line, "end_col": usize::MAX,
            "message": message, "hints": [hint]});
        if let (Some(d), Some(extra)) = (d.as_object_mut(), extra.as_object()) { d.extend(extra.clone()) }
        Some(d)
    }).collect()
}

/// Compile with the writer's own TeX: latexmk (MacTeX, TeX Live) or else Tectonic. On failure,
/// returns the lines of the log that say what went wrong.
async fn run_latex(file: &Path, out: &Path) -> Result<(), String> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let program = re(r"(?i)%\s*!TEX\s+(?:TS-)?program\s*=\s*(\w+)").captures(&text).map(|c| c[1].to_lowercase());
    let mut cmd = if on_path("latexmk") {
        let engine = match program.as_deref() {
            Some("xelatex") => "-pdfxe",
            Some("lualatex") => "-pdflua",
            _ => "-pdf",
        };
        let mut cmd = Command::new("latexmk");
        cmd.no_window();
        cmd.args([engine, "-interaction=nonstopmode", "-synctex=1", "-file-line-error"]).arg(format!("-outdir={}", out.display()));
        cmd
    } else if on_path("tectonic") {
        let mut cmd = Command::new("tectonic");
        cmd.no_window();
        // Keep what TeX wrote for references and contents, and read it back on the next build:
        // TeX then runs once, not three times, unless a reference changed (on 34 pages, 0.6 s
        // instead of 1.3 s). A failed build keeps none of it, so an error cannot stick.
        cmd.args(["--synctex", "--keep-logs", "--keep-intermediates", "-Z"]).arg(format!("search-path={}", out.display()));
        cmd.arg("--outdir").arg(out);
        cmd
    } else {
        return Err(if cfg!(target_os = "macos") {
            "LaTeX preview needs TeX. Install MacTeX (tug.org/mactex) or Tectonic (brew install tectonic).".into()
        } else if cfg!(windows) {
            "LaTeX preview needs TeX. Install Tectonic or MiKTeX (miktex.org): Check Setup can do it.".into()
        } else {
            "LaTeX preview needs TeX. Install Tectonic or your system's TeX.".into()
        });
    };
    fs::create_dir_all(out).map_err(err)?;
    let o = cmd.arg(file.file_name().unwrap()).current_dir(file.parent().unwrap()).stdin(Stdio::null()).output().await.map_err(err)?;
    if o.status.success() {
        return Ok(());
    }
    let log = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    let lines: Vec<&str> = log.lines().collect();
    let errors: Vec<&str> = lines.iter().copied().filter(|l| l.starts_with('!') || l.contains(".tex:") || l.starts_with("error") || l.starts_with("l.")).take(12).collect();
    Err(if errors.is_empty() { lines[lines.len().saturating_sub(8)..].join("\n") } else { errors.join("\n") })
}

/// Quarto renders the file, serves it, and renders it again on every save.
async fn quarto_preview(rel: &str, asked: u64) -> Result<(), String> {
    let (file, id) = {
        let mut w = ws();
        let Some(id) = w.start_preview(asked) else { return Ok(()) };
        (w.path(rel)?, id)
    };
    let port = free_port()?;
    let mut child = Command::new("quarto").no_window()
        .arg("preview")
        .arg(file.file_name().unwrap())
        .args(["--no-browser", "--host", "127.0.0.1", "--port", &port.to_string()])
        .current_dir(file.parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| if e.kind() == ErrorKind::NotFound { "Quarto preview needs Quarto: quarto.org/docs/get-started".into() } else { err(e) })?;
    // Keep what it prints last, to say why it failed.
    let said = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
    let (stdout, stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    tokio::spawn(keep_lines(stdout, said.clone()));
    tokio::spawn(keep_lines(stderr, said.clone()));
    keep_preview(child, id);
    // Wait until it listens: the first render can take a while (R or Python code runs in it).
    for _ in 0..1200 {
        if ws().preview_id != id {
            return Ok(()); // another preview replaced this one
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            send(json!({"type": "preview", "path": rel, "kind": "live", "url": format!("http://127.0.0.1:{port}/")}));
            return Ok(());
        }
        let exited = ws().preview_proc.as_mut().map(|c| c.try_wait().is_ok_and(|s| s.is_some()));
        if exited == Some(true) {
            return Err(format!("Quarto could not render {rel}:\n{}", why(&lock(&said).join("\n"))));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("Quarto took more than two minutes to render {rel}."))
}

/// What a tool printed when it failed, short: its "ERROR: ..." line and what follows up to the
/// stack trace, or else its last lines.
pub fn why(output: &str) -> String {
    let output = re(r"\x1b\[[0-9;]*m").replace_all(output, "");
    let lines: Vec<&str> = output.lines().collect();
    let from = lines.iter().position(|l| l.trim_start().to_lowercase().starts_with("error")).unwrap_or(lines.len().saturating_sub(8));
    let why: Vec<&str> = lines[from..].iter().copied().take_while(|l| !l.starts_with("Stack trace")).take(8).collect();
    why.join("\n").trim_end().to_string()
}

async fn keep_lines(stream: impl tokio::io::AsyncRead + Unpin, said: std::sync::Arc<Mutex<Vec<String>>>) {
    use tokio::io::AsyncBufReadExt;
    let mut lines = tokio::io::BufReader::new(stream).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let mut said = lock(&said);
        said.push(line);
        if said.len() > 40 {
            said.remove(0);
        }
    }
}

/// A click in the preview: show that place in the editor.
async fn follow(mut incoming: impl Stream<Item = Result<tungstenite::Message, tungstenite::Error>> + Unpin) {
    // Ends when the preview is closed or replaced.
    while let Some(Ok(raw)) = incoming.next().await {
        let msg: Value = raw.to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
        if msg["event"] != "editorScrollTo" || !msg["start"].as_array().is_some_and(|s| !s.is_empty()) {
            continue;
        }
        let p = PathBuf::from(msg["filepath"].as_str().unwrap_or(""));
        let p = p.canonicalize().unwrap_or(p);
        if let Some(rel) = ws().root.as_ref().and_then(|root| p.strip_prefix(root).ok()) {
            // Not text inside a package.
            send(json!({"type": "jump", "path": page(rel), "line": msg["start"][0], "col": msg["start"][1]}));
            // The click went to the preview's own web view: the keys go back to the editor.
            if let Some(page) = APP.get().and_then(|app| app.get_webview("main")) {
                let _ = page.set_focus();
            }
        }
    }
}

// ---------- export ----------

/// Export formats: the file extension, Pandoc's name for it, and Quarto's.
const FORMATS: [(&str, &str, &str); 8] = [
    ("pdf", "pdf", "pdf"),
    ("docx", "docx", "docx"),
    ("odt", "odt", "odt"),
    ("html", "html", "html"),
    ("epub", "epub", "epub"),
    ("md", "markdown", "md"),
    ("tex", "latex", "latex"),
    ("typ", "typst", "typst"),
];

static EXPORTED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new()); // the files "reveal" may open

/// Export the document `rel` belongs to as `to` (a file extension). Asks where to save.
/// None: the writer cancelled.
async fn export(rel: &str, to: &str) -> Result<Option<PathBuf>, String> {
    let (root, file, bib) = {
        let w = ws();
        let main = w.main_of(rel);
        let bib = w.bib_file(&main).ok().filter(|(_, linked)| *linked).and_then(|(b, _)| w.path(&b).ok());
        (w.root()?.to_path_buf(), w.path(&main)?, bib)
    };
    if !FORMATS.iter().any(|f| f.0 == to) {
        return Err(format!("Quire cannot export to .{to}."));
    }
    let name = file.with_extension(to).file_name().unwrap().to_string_lossy().into_owned();
    let Some(dest) = save_dialog(file.parent().unwrap(), &name).await else {
        return Ok(None);
    };
    send(json!({"type": "exporting", "name": dest.file_name().map(|n| n.to_string_lossy())}));
    // One folder per document, outside the project. LaTeX reuses its build files there.
    let tmp = std::env::temp_dir().join(format!("quire-export-{:x}", hash(&file)));
    let made = tmp.join(format!("{}.{to}", file.file_stem().unwrap().to_string_lossy()));
    let _ = fs::remove_file(&made); // never hand over an older export
    convert(&file, &root, to, bib, &tmp).await?;
    if !made.is_file() {
        return Err(format!("The export made no .{to} file."));
    }
    if let (Ok(rel), Ok(text)) = (dest.strip_prefix(&root), read_text(&made)) {
        let mut w = ws();
        if w.is_text(rel) {
            w.known.insert(rel.to_string_lossy().into_owned(), text); // the writer's own file, not a change to review
        }
    }
    fs::copy(&made, &dest).map_err(err)?;
    lock(&EXPORTED).push(dest.clone());
    Ok(Some(dest))
}

/// Write `file` as `to` into `tmp`, with the tool that suits the language: the app's own Typst
/// for Typst PDF and web page, the writer's TeX for LaTeX PDF, Quarto for Quarto and Markdown,
/// Pandoc for the rest.
async fn convert(file: &Path, root: &Path, to: &str, bib: Option<PathBuf>, tmp: &Path) -> Result<(), String> {
    fs::create_dir_all(tmp).map_err(err)?; // a document's first build
    let (_, writer, quarto_format) = FORMATS.iter().copied().find(|f| f.0 == to).unwrap();
    let lang = lang_of(&file.to_string_lossy());
    let name = file.file_name().unwrap();
    let out = tmp.join(file.with_extension(to).file_name().unwrap());
    let mut cmd = match (lang, to) {
        (Lang::Typst, "pdf") => return engine::build(file, root, &out).await.map_err(|e| why(&e)),
        (Lang::Typst, "html") => {
            engine::build(file, root, &out).await.map_err(|e| why(&e))?;
            // Typst's web page comes with no style: give it the app's.
            let html = fs::read_to_string(&out).map_err(err)?;
            return fs::write(&out, html.replacen("</head>", &format!("<style>{DOCUMENT_CSS}</style></head>"), 1)).map_err(err);
        }
        (Lang::Latex, "pdf") => return run_latex(file, tmp).await,
        (Lang::Typst, "docx") => {
            // Pandoc reads Typst only in part: it fails on packages such as cetz. Typst
            // writes the document as HTML, and Pandoc turns that into Word.
            let html = out.with_extension("html");
            engine::build(file, root, &html).await.map_err(|e| why(&e))?;
            picture_files(&html)?;
            let mut cmd = pandoc()?;
            // Typst's web page keeps <h1> for the title: its = headings are <h2>.
            cmd.args(["-f", "html", "-t", "docx", "--shift-heading-level-by=-1"]).arg(&html).arg("-o").arg(&out);
            cmd.arg("--reference-doc").arg(style_file("reference.docx", REFERENCE_DOCX)?);
            cmd
        }
        // Quarto documents keep Quarto's own look (and the one their settings choose); Markdown
        // gets the app's, from Pandoc, as its preview has. Not Typst source: Quarto writes that
        // next to the document, over any file of that name.
        (Lang::Quarto, _) | (Lang::Markdown, "pdf") if to != "typ" && on_path("quarto") => {
            let format = match quarto_format {
                "pdf" => quarto_pdf(&fs::read_to_string(file).unwrap_or_default()),
                f => f,
            };
            let mut cmd = Command::new("quarto");
            cmd.arg("render").arg(name).args(["--to", format, "--output-dir"]).arg(tmp);
            if to == "html" {
                cmd.args(["-M", "embed-resources:true"]); // one file, images inside
            }
            cmd
        }
        (Lang::Markdown, "pdf") => return Err("PDF from Markdown needs Quarto: quarto.org/docs/get-started".into()),
        _ => {
            let mut cmd = pandoc()?;
            let from = match lang {
                Lang::Typst => "typst",
                Lang::Latex => "latex",
                _ => "markdown",
            };
            cmd.args(["-f", from, "-t", writer]).arg(name).arg("-o").arg(&out);
            match to {
                "tex" | "typ" => {
                    cmd.arg("-s"); // a whole document, with its preamble
                }
                "md" => {}
                _ => {
                    // Citations become text, from the .bib file the document names.
                    cmd.arg("--citeproc");
                    if let Some(bib) = &bib {
                        cmd.arg("--bibliography").arg(bib);
                    }
                    if to == "html" {
                        cmd.args(["-s", "--embed-resources", "--mathml", "--css"]).arg(style_file("document.css", DOCUMENT_CSS.as_bytes())?);
                    }
                    if to == "docx" {
                        cmd.arg("--reference-doc").arg(style_file("reference.docx", REFERENCE_DOCX)?);
                    }
                }
            }
            cmd
        }
    };
    let _rendering = cmd.as_std().get_args().next().is_some_and(|a| a == "render").then(|| Rendering::start(file));
    let o = cmd.current_dir(file.parent().unwrap()).stdin(Stdio::null()).output().await.map_err(err)?;
    if !o.status.success() {
        return Err(why(&(String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))));
    }
    Ok(())
}

/// Typst's web page holds its pictures as base64 text, and Pandoc takes seconds over each large
/// one: write them to files next to the page, which Pandoc reads at once.
fn picture_files(html: &Path) -> Result<(), String> {
    let text = fs::read_to_string(html).map_err(err)?;
    let mut n = 0;
    let text = re(r#"src="data:image/([\w+]+);base64,([^"]*)""#).replace_all(&text, |c: &regex::Captures| {
        n += 1;
        let file = html.with_extension(format!("{n}.{}", c[1].trim_end_matches("+xml")));
        match unbase64(&c[2]).map(|bytes| fs::write(&file, bytes)) {
            Some(Ok(())) => format!("src=\"{}\"", file.display()),
            _ => c[0].to_string(), // left as it was: slower, still right
        }
    });
    fs::write(html, text.as_bytes()).map_err(err)
}

/// Standard base64, as in a data: URL. None when it is not base64.
fn unbase64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6 | v as u32) & 0xffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// How a document looks: as a web page (the Markdown preview's look too) and in Word.
const DOCUMENT_CSS: &str = include_str!("../../web/document.css");
const REFERENCE_DOCX: &[u8] = include_bytes!("../style/reference.docx");

/// A file of the app's own, written where Pandoc can read it.
fn style_file(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let p = std::env::temp_dir().join(format!("quire-{name}"));
    if fs::read(&p).ok().as_deref() != Some(bytes) {
        fs::write(&p, bytes).map_err(err)?;
    }
    Ok(p)
}

/// Documents Quarto renders now (no end yet), or finished rendering under two seconds ago.
/// What it writes next to one for that time (`report.typ`, `report_files/`) is its own work:
/// not a change to review, not a file for the explorer, and no reason to build again.
static RENDERING: Mutex<Vec<(PathBuf, Option<Instant>)>> = Mutex::new(Vec::new());

/// `doc` renders until this is dropped.
struct Rendering(PathBuf);

impl Rendering {
    fn start(doc: &Path) -> Self {
        lock(&RENDERING).push((doc.into(), None));
        Rendering(doc.into())
    }
}

impl Drop for Rendering {
    fn drop(&mut self) {
        if let Some(r) = lock(&RENDERING).iter_mut().find(|(d, end)| *d == self.0 && end.is_none()) {
            r.1 = Some(Instant::now());
        }
        // Then the explorer shows what Quarto left (an export into the project, say).
        tauri::async_runtime::spawn(async {
            tokio::time::sleep(Duration::from_millis(2100)).await;
            let w = ws();
            if w.root.is_some() {
                send(w.state());
            }
        });
    }
}

/// Whether `p` is a file Quarto writes next to a document it is rendering.
fn quarto_output(p: &Path) -> bool {
    const OUT: [&str; 9] = ["typ", "tex", "pdf", "docx", "odt", "epub", "html", "md", "quarto_ipynb"];
    let mut r = lock(&RENDERING);
    r.retain(|(_, end)| end.is_none_or(|t| t.elapsed() < Duration::from_secs(2)));
    r.iter().any(|(doc, _)| {
        let (Some(dir), Some(stem)) = (doc.parent(), doc.file_stem()) else { return false };
        let Some(first) = p.strip_prefix(dir).ok().and_then(|rest| rest.components().next()) else { return false };
        let (name, stem) = (first.as_os_str().to_string_lossy(), stem.to_string_lossy());
        let out = Path::new(&*name).extension().and_then(|e| e.to_str()).is_some_and(|e| OUT.contains(&e));
        p != doc && (name == format!("{stem}_files") || (name.starts_with(&format!("{stem}.")) && out))
    })
}

/// Quarto's way to a PDF: through Typst, which Quarto carries, so no TeX is needed. A
/// document whose front matter sets up LaTeX PDF keeps it.
fn quarto_pdf(text: &str) -> &'static str {
    let front = text.strip_prefix("---").and_then(|t| t.split("\n---").next()).unwrap_or("");
    if re(r"(?m)^(format:\s*pdf\b|\s+pdf\s*:)").is_match(front) { "pdf" } else { "typst" }
}

/// Pandoc on its own, or the copy inside Quarto.
fn pandoc() -> Result<Command, String> {
    if on_path("pandoc") {
        let mut cmd = Command::new("pandoc");
        cmd.no_window();
        return Ok(cmd);
    }
    if let Some(inside) = quarto_pandoc() {
        let mut cmd = Command::new(inside);
        cmd.no_window();
        return Ok(cmd);
    }
    if on_path("quarto") {
        let mut cmd = Command::new("quarto");
        cmd.no_window();
        cmd.arg("pandoc");
        return Ok(cmd);
    }
    Err("Export to Word and other formats needs Pandoc (brew install pandoc) or Quarto (quarto.org).".into())
}

/// The Pandoc inside Quarto, run directly: `quarto pandoc` takes half a second to start it.
/// Quarto keeps it in tools/<arch>/ next to its own launcher.
fn quarto_pandoc() -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let quarto = std::env::split_paths(&paths).map(|d| d.join("quarto")).find(|p| p.is_file())?;
    let p = quarto.canonicalize().ok()?.parent()?.join("tools").join(std::env::consts::ARCH).join("pandoc");
    p.is_file().then_some(p)
}

/// The save dialog of an export. None: cancelled.
async fn save_dialog(dir: &Path, name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            r#"POSIX path of (choose file name with prompt "Export as" default name "{}" default location (POSIX file "{}"))"#,
            escape(name),
            escape(&dir.to_string_lossy())
        );
        let out = Command::new("osascript").args(["-e", &script]).stderr(Stdio::null()).output().await.ok()?;
        Some(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())).filter(|p| !p.as_os_str().is_empty())
    }
    #[cfg(not(target_os = "macos"))]
    {
        use tauri_plugin_dialog::DialogExt;
        let app = APP.get()?;
        app.dialog()
            .file()
            .set_title("Export As")
            .set_file_name(name)
            .set_directory(dir)
            .blocking_save_file()
            .and_then(|f| f.into_path().ok())
    }
}

/// The key a bib text already gives the paper with this DOI.
fn doi_key(text: &str, doi: &str) -> Option<String> {
    let dup = re(&format!(r#"(?i)\bdoi\s*=\s*[{{"]\s*{}\s*[}}"]"#, regex::escape(doi)));
    let d = dup.find(text)?;
    BIB_KEY.captures_iter(&text[..d.start()]).last().map(|k| k[1].to_string())
}

/// The bib text with `entry` added at its end, under `want` (the key a writer's text already
/// uses) or else a fresh key. Returns the key and the new text.
fn add_entry(text: &str, entry: &str, want: Option<&str>) -> Result<(String, String), String> {
    let entry = entry.trim();
    let m = BIB_KEY.captures(entry).filter(|m| m.get(0).unwrap().start() == 0).ok_or("doi.org has no BibTeX for this paper.")?;
    let taken: HashSet<String> = BIB_KEY.captures_iter(text).map(|c| c[1].to_string()).collect();
    let key = match want {
        Some(k) if !re(r"^[A-Za-z0-9_:.+/-]+$").is_match(k) => {
            return Err(format!("{k} cannot be a citation key. Use letters, digits and - _ : . only."));
        }
        Some(k) if taken.iter().any(|t| t.eq_ignore_ascii_case(k)) => return Err(format!("{k} is already used for a different paper in the bibliography.")),
        Some(k) => k.to_string(),
        None => cite_key(entry, &taken),
    };
    let at = m.get(1).unwrap();
    let entry = format!("{}{key}{}", &entry[..at.start()], &entry[at.end()..]);
    let new = if text.trim().is_empty() { String::new() } else { format!("{}\n\n", text.trim_end()) } + &entry + "\n";
    Ok((key, new))
}

/// Add the paper for a DOI or arXiv ID to the .bib file. Returns its key. With `want`, the
/// entry gets that key; if the paper is already there under another, that key comes back
/// as "key" with the wanted one as "wanted".
async fn cite(ident: &str, from: &str, want: Option<&str>) -> Result<Value, String> {
    let doi = doi_of(ident)?;
    let (rel, linked, p) = {
        let w = ws();
        let (rel, linked) = w.bib_file(from)?;
        let p = w.path(&rel)?;
        (rel, linked, p)
    };
    let text = if p.exists() { read_text(&p)? } else { String::new() };
    // Already there: reuse its key.
    if let Some(key) = doi_key(&text, &doi) {
        return Ok(json!({"key": key, "bib": rel, "linked": linked, "added": false, "wanted": want}));
    }
    let entry = fetch_bibtex(&doi).await?;
    let mut w = ws();
    // Read again: the agent or the writer may have changed it while doi.org answered.
    let text = if p.exists() { read_text(&p)? } else { String::new() };
    let (key, new) = add_entry(&text, &entry, want).map_err(|e| e.replace("this paper", &doi))?;
    let tracked = w.known.contains_key(&rel) || !p.exists();
    if tracked {
        w.known.insert(rel.clone(), new.clone()); // the writer asked for it: not a change to review
    }
    if p.exists() {
        w.keep(&rel, &text, true);
    }
    fs::write(&p, &new).map_err(err)?;
    if tracked {
        send(json!({"type": "file_changed", "path": rel, "content": new, "baseline": w.baseline.get(&rel)}));
        send(w.state()); // the keys the project cites are judged again: a citation for the new entry no longer points nowhere
    }
    Ok(json!({"key": key, "bib": rel, "linked": linked, "added": true, "wanted": want}))
}

async fn start_agent(agent_id: &str) -> Result<(), String> {
    let root = ws().root.clone();
    let Some(root) = root else {
        // No folder yet: remember the choice, start on open.
        BRIDGE.set_agent_id(agent_id);
        send(json!({"type": "agent", "id": agent_id, "ready": false}));
        return Ok(());
    };
    send(json!({"type": "status", "text": format!("Starting {}...", find_agent(agent_id)?.name)}));
    match BRIDGE.start(agent_id, &root).await {
        Ok(true) => send(json!({"type": "agent", "id": agent_id, "ready": true})),
        Ok(false) => {}
        Err(e) => BRIDGE.failed(agent_id, e),
    }
    Ok(())
}

/// Start the agent again, as if the writer picked it (when it quit on its own).
pub fn restart_agent(id: &str) {
    tokio::spawn(safe(json!({"type": "set_agent", "id": id})));
}

/// Where the writer's new work goes: the system's folder picker. On the Mac osascript asks
/// with the prompt in the dialog's title bar; elsewhere the app's own dialog does.
async fn pick_folder(prompt: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .args(["-e", &format!(r#"POSIX path of (choose folder with prompt "{prompt}")"#)])
            .stderr(Stdio::null())
            .output()
            .await
            .ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|p| !p.is_empty())
    }
    #[cfg(not(target_os = "macos"))]
    {
        use tauri_plugin_dialog::DialogExt;
        let app = APP.get()?;
        app.dialog().file().set_title(prompt).blocking_pick_folder().and_then(|f| f.into_path().ok().map(|p| page(&p)))
    }
}

/// The Figure button's chooser. None is Cancel. On the Mac osascript's "User canceled" (-128)
/// is the only quiet exit; any other failure is reported. Elsewhere the app's own dialog does.
async fn pick_image() -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .args(["-e", r#"POSIX path of (choose file of type {"public.image", "com.adobe.pdf"} with prompt "Choose a picture to add")"#])
            .output()
            .await
            .map_err(|e| format!("The picture chooser could not open. {}", err(e)))?;
        if out.status.success() {
            return Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|p| !p.is_empty()));
        }
        let why = String::from_utf8_lossy(&out.stderr);
        if why.contains("-128") { Ok(None) } else { Err("The picture chooser could not open. Drop the picture on the editor instead.".into()) }
    }
    #[cfg(not(target_os = "macos"))]
    {
        use tauri_plugin_dialog::DialogExt;
        let app = APP.get().ok_or("The picture chooser could not open. Drop the picture on the editor instead.")?;
        Ok(app.dialog().file().set_title("Choose a picture to add").add_filter("Pictures", &["png", "jpg", "jpeg", "gif", "svg", "webp", "pdf"]).blocking_pick_file().and_then(|f| f.into_path().ok().map(|p| page(&p))))
    }
}

/// The kinds of new project: id, name, starter file and its text.
const TEMPLATES: [(&str, &str, &str, &str); 5] = [
    ("typst", "Typst", "main.typ", include_str!("../templates/main.typ")),
    ("latex", "LaTeX", "main.tex", include_str!("../templates/main.tex")),
    ("quarto", "Quarto", "index.qmd", include_str!("../templates/index.qmd")),
    ("markdown", "Markdown", "main.md", include_str!("../templates/main.md")),
    ("smart", "Smart", "main.md", include_str!("../templates/smart.md")),
];

/// Put the starter file of a new project in `dir`, never over a file already there. A Smart
/// document also gets its side file, which is what makes it Smart.
fn write_template(dir: &str, (kind, _, file, text): (&str, &str, &str, &str)) -> Result<(), String> {
    let p = Path::new(dir).join(file);
    fs::File::create_new(&p).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => format!("{file} already exists in that folder. Open that folder instead."),
        _ => e.to_string(),
    })?;
    fs::write(&p, text).map_err(err)?;
    if kind == "smart" {
        write_side(&side_path(Path::new(dir), file), &json!({"brief": "", "voice": "inkling", "comments": []}))?;
    }
    Ok(())
}

/// Where a Smart document keeps its brief, its voice and its comments: a hidden file in the
/// project, so the document itself stays plain Markdown. A folder's documents keep theirs in
/// the folder of the same name under `.quire/smart`.
fn side_path(root: &Path, rel: &str) -> PathBuf {
    root.join(".quire/smart").join(format!("{rel}.json"))
}

fn write_side(p: &Path, data: &Value) -> Result<(), String> {
    fs::create_dir_all(p.parent().unwrap()).map_err(err)?;
    fs::write(p, serde_json::to_string_pretty(data).map_err(|e| e.to_string())?).map_err(err)
}

async fn chat(text: &str, path: Option<&str>, selection: Option<&str>, plain: Option<Plain>) {
    let turn = {
        let mut w = ws();
        w.turn += 1;
        w.turn
    };
    let mut context = path.filter(|p| !p.is_empty()).map_or(String::new(), |p| format!("\n\n(The writer has {p} open.)"));
    if let Some(selection) = selection.filter(|s| !s.is_empty()) {
        context += &format!("\n\nSelected text:\n{selection}");
    }
    let rules = ws().rules();
    if plain.is_none() {
        context += &format!("\n\n{rules}{EXPLAIN}");
    }
    send(json!({"type": "turn_start", "turn": turn, "text": text}));
    let asked = match &plain {
        None => BRIDGE.prompt("chat", &format!("{text}{context}")).await.map(|(stop, _)| stop),
        Some(model) => talk(model, text, path, selection).await.map(|reply| match reply {
            Some(reply) => {
                send(json!({"type": "update", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": reply}}}));
                "end_turn".into()
            }
            None => "cancelled".into(),
        }),
    };
    let stop = asked.unwrap_or_else(|e| {
        send(json!({"type": "error", "message": e}));
        "error".into()
    });
    // A plain model changes no files, so its turn has nothing to restore.
    send(json!({"type": "turn_end", "turn": turn, "stop": stop, "plain": plain.is_some()}));
}

// The chat with a model that only answers (an API or Apple's): the talk so far, the writer's
// messages and the replies by turns. Another folder starts it afresh.
static TALK: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// One message to the chat's plain model, with the open file and the selection, and its answer.
async fn talk(model: &Plain, text: &str, path: Option<&str>, selection: Option<&str>) -> Result<Option<String>, String> {
    // Apple's model reads about 3,000 words in all, an API far more.
    let (file_room, talk_room) = if matches!(model, Plain::Apple) { (2_000, 4_000) } else { (24_000, 24_000) };
    let path = path.filter(|p| !p.is_empty());
    let mut ask = format!(
        "You are the writing assistant in Quire, an editor for {} documents. You cannot change files or run tools: \
         when you suggest a change, show the new text so the writer can copy it.",
        language_name(path.unwrap_or(""))
    );
    if let Some(content) = path.and_then(|p| ws().read(p)) {
        // ponytail: the start of a long file only; a window around the cursor if that matters.
        let start: String = content.chars().take(file_room).collect();
        let more = if start.len() < content.len() { "\n(The file goes on.)" } else { "" };
        ask += &format!("\n\nThe writer has {} open:\n{start}{more}", path.unwrap_or(""));
    }
    if let Some(selection) = selection.filter(|s| !s.is_empty()) {
        ask += &format!("\n\nSelected text:\n{selection}");
    }
    ask += &format!("\n\nThe writer says:\n{text}");
    let mut talk = lock(&TALK).clone();
    while talk.len() >= 2 && talk.iter().map(String::len).sum::<usize>() > talk_room {
        talk.drain(..2); // the oldest exchange goes first
    }
    talk.push(ask);
    let reply = chat_plain(model, &talk).await?;
    if let Some(reply) = &reply {
        lock(&TALK).extend([text.to_string(), reply.clone()]);
    }
    Ok(reply)
}

/// Tells the page whether Apple's model can answer here. Only macOS has it.
async fn send_apple() {
    if cfg!(target_os = "macos") {
        let why = apple_problem().await;
        send(json!({"type": "apple", "available": why.is_none(), "why": why.unwrap_or_default()}));
    }
}

/// Write a file so that a full disk or a crash halfway cannot leave it cut short: a hidden copy
/// next to it first, then the file itself (written in place, it keeps its tags and links).
fn write_safe(p: &Path, content: &str) -> std::io::Result<()> {
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    let copy = p.with_file_name(format!(".{name}.quire-saving"));
    if p.exists() {
        fs::OpenOptions::new().write(true).open(p)?; // read-only: say so before anything is written
    }
    let content = &as_in_file(&fs::read(p).unwrap_or_default(), content);
    if let Err(e) = fs::write(&copy, content) {
        let _ = fs::remove_file(&copy);
        return Err(e);
    }
    fs::write(p, content)?; // the copy stays when this fails: it holds the text
    let _ = fs::remove_file(&copy);
    Ok(())
}

/// The app or the Mac stopped in the middle of `write_safe`: the file holds only the start of its
/// copy. Finish the write.
fn finish_write(p: &Path) {
    let copy = p.with_file_name(format!(".{}.quire-saving", p.file_name().unwrap_or_default().to_string_lossy()));
    let Ok(whole) = fs::read(&copy) else { return };
    if fs::read(p).is_ok_and(|cut| whole.starts_with(&cut)) && fs::write(p, &whole).is_ok() {
        let _ = fs::remove_file(&copy);
    }
}

/// `text` with the byte order mark and the line endings the file has (`old`), so a save changes
/// only the lines the writer changed. Lines before and after the change keep their own ending; in
/// between, and for new lines, the ending the file uses most.
fn as_in_file(old: &[u8], text: &str) -> String {
    let old = std::str::from_utf8(old).unwrap_or("");
    let (mark, old) = old.strip_prefix('\u{feff}').map_or(("", old), |rest| ("\u{feff}", rest));
    if !old.contains('\r') {
        return format!("{mark}{text}");
    }
    let mut was: Vec<(&str, &str)> = vec![]; // each line and what ends it
    let mut rest = old;
    while let Some(at) = rest.find(['\r', '\n']) {
        let end = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        was.push((&rest[..at], &rest[at..at + end]));
        rest = &rest[at + end..];
    }
    let most = ["\r\n", "\n", "\r"].into_iter().rev().max_by_key(|e| was.iter().filter(|l| l.1 == *e).count()).unwrap();
    let lines: Vec<&str> = text.split('\n').collect();
    let (now, last) = lines.split_at(lines.len() - 1);
    let same = was.iter().zip(now).take_while(|(w, n)| w.0 == **n).count();
    let after = was[same..].iter().rev().zip(now[same..].iter().rev()).take_while(|(w, n)| w.0 == **n).count();
    let mut out = String::from(mark);
    for (i, line) in now.iter().enumerate() {
        out += line;
        out += if i < same { was[i].1 } else if i >= now.len() - after { was[was.len() - (now.len() - i)].1 } else { most };
    }
    out + last[0]
}

// Messages that read or write files. Each carries the folder the page is showing, so a
// page still showing another folder can never write into this one.
const FILE_OPS: [&str; 21] = ["add_rule", "list_history", "snapshot", "pick_image", "import_image", "paste_image", "open_file", "save", "smart_save", "typed", "review", "create", "rename", "rename_label", "replace_in_project", "undo_operation", "delete", "preview", "restore", "cite", "export"];

fn field<'a>(msg: &'a Value, key: &str) -> Result<&'a str, String> {
    msg[key].as_str().ok_or_else(|| format!("'{key}' is missing"))
}

async fn handle(msg: &Value) -> Result<(), String> {
    let t = field(msg, "type")?;
    if FILE_OPS.contains(&t) {
        let root = ws().root.as_ref().map(|r| page(r));
        if root.is_none() || msg["root"].as_str() != root.as_deref() {
            return Err("This page was showing a different folder, so nothing was changed. Reload the page.".into());
        }
    }
    let f = |key| field(msg, key);
    let opt = |key: &str| msg[key].as_str();
    match t {
        "hello" => hello(),
        "open_folder" | "new_project" => {
            // A new project: its kind first, then the folder, which gets the kind's starter file.
            let template = match t {
                "new_project" => {
                    let kind = f("kind")?;
                    Some(*TEMPLATES.iter().find(|k| k.0 == kind).ok_or(format!("Unknown kind of document: {kind}"))?)
                }
                _ => None,
            };
            let prompt = template.map_or("Open a folder".into(), |k| format!("Choose the folder for the new {} document", k.1));
            let path = match opt("path").filter(|p| !p.is_empty()) {
                Some(p) => Some(p.to_string()),
                None => pick_folder(&prompt).await,
            };
            if let Some(path) = path {
                if let Some(k) = template {
                    write_template(&path, k)?;
                }
                ws().open(&path)?;
                lock(&TALK).clear();
                start_agent(&BRIDGE.agent_id().unwrap_or(DEFAULT_AGENT.into())).await?;
            }
        }
        "open_file" => {
            let rel = f("path")?;
            if !is_text_ext(Path::new(rel)) {
                let name = Path::new(rel).file_name().map_or(rel.into(), |n| n.to_string_lossy());
                return Err(format!("{name} is not a text file, so it cannot be opened here."));
            }
            let w = ws();
            let content = w.read(rel).ok_or_else(|| {
                let why = w.path(rel).and_then(|p| read_text(&p)).err().unwrap_or_else(|| "It is larger than 2 MB.".into());
                format!("{rel} cannot be opened. {}", if why.ends_with("not UTF-8 text.") { "It is not saved as UTF-8 text. Save it as UTF-8 in the program that made it.".into() } else { why })
            })?;
            send(json!({"type": "file", "path": rel, "content": content, "baseline": w.baseline.get(rel), "smart": w.read_side(rel)}));
        }
        "smart_save" => ws().save_side(f("path")?, &msg["data"])?,
        "save" => {
            let ok = ws().save(f("path")?, f("content")?, opt("baseline").map(String::from))?;
            // The page waits for this answer before it lets the text go.
            send(json!({"type": "saved", "path": f("path")?, "req": msg["req"], "ok": ok}));
        }
        "search" => {
            let (hits, more) = ws().find(f("query")?, msg["case"].as_bool().unwrap_or(false), msg["word"].as_bool().unwrap_or(false), 2000, opt("path").zip(opt("content")));
            send(json!({"type": "search_result", "req": msg["req"], "hits": hits, "more": more}));
        }
        "typed" => {
            let mut w = ws();
            w.typed(f("path")?, f("content")?)?;
            if let Some(main) = opt("main") { w.queue_diagnostics(main, msg["generation"].as_u64().unwrap_or(0))?; }
        },
        "review" => {
            // Review decisions (accept/reject) while the text itself is not saved yet.
            let mut w = ws();
            let rel = w.norm(f("path")?)?;
            w.set_baseline(&rel, None, opt("baseline").map(String::from));
        }
        "snapshot" => {
            // The text in the editor right before a restore replaces it: it must come back with one click.
            let w = ws();
            w.keep(&w.norm(f("path")?)?, f("content")?, true);
        }
        "list_history" => {
            let w = ws();
            let rel = w.norm(f("path")?)?;
            send(json!({"type": "history", "req": msg["req"], "path": rel, "versions": w.versions(&rel)}));
        }
        "create" => ws().create(f("path")?, msg["folder"].as_bool().unwrap_or(false))?,
        "rename" => ws().rename(f("from")?, f("to")?, &msg["req"])?,
        "import_image" => {
            let mut w = ws();
            let added = w.import_image(f("from")?);
            send(w.image_reply(&msg["req"], f("path")?, added));
        }
        "pick_image" => {
            // The chooser runs before the workspace is locked: it waits for the writer.
            let choice = pick_image().await;
            let mut w = ws();
            let reply = match choice {
                Ok(choice) => w.picked_image(&msg["req"], f("path")?, choice),
                Err(error) => w.image_reply(&msg["req"], f("path")?, Err(error)),
            };
            send(reply);
        }
        "paste_image" => {
            let mut w = ws();
            let added = match unbase64(f("data")?) {
                Some(bytes) => w.paste_image(f("name")?, f("mime")?, &bytes).map(|p| (p, true)),
                None => Err("That picture could not be read.".into()),
            };
            send(w.image_reply(&msg["req"], f("path")?, added));
        }
        "rename_label" => {
            // The answer carries the reason when it is refused: the page shows it by the name box.
            let result = ws().rename_label(f("path")?, f("from")?, f("to")?);
            let reply = match result {
                Ok((files, places)) => json!({"ok": true, "files": files, "places": places, "op": ws().next_operation, "paths": ws().operations.last().map_or(vec![], |o| o.files.keys().cloned().collect::<Vec<_>>())}),
                Err(error) => json!({"ok": false, "error": error}),
            };
            send(json!({"type": "label_renamed", "req": msg["req"], "from": f("from")?, "to": f("to")?, "result": reply}));
        }
        "replace_in_project" => {
            let expected: Vec<(String, usize)> = msg["expected"].as_array().map_or(vec![], |a| a.iter().map(|e| (e["path"].as_str().unwrap_or("").to_string(), e["count"].as_u64().unwrap_or(0) as usize)).collect());
            let result = ws().replace_in_project(f("query")?, msg["case"].as_bool().unwrap_or(false), msg["word"].as_bool().unwrap_or(false), f("replacement")?, &expected);
            let reply = match result {
                Ok((files, places)) => json!({"ok": true, "files": files, "places": places, "op": ws().next_operation, "paths": ws().operations.last().map_or(vec![], |o| o.files.keys().cloned().collect::<Vec<_>>())}),
                Err(error) => json!({"ok": false, "error": error}),
            };
            send(json!({"type": "replace_result", "req": msg["req"], "result": reply}));
        }
        "undo_operation" => {
            let result = ws().undo_operation(msg["op"].as_u64().unwrap_or(0));
            let reply = match result {
                Ok((restored, skipped)) => json!({"ok": true, "restored": restored, "skipped": skipped}),
                Err(error) => json!({"ok": false, "error": error}),
            };
            send(json!({"type": "operation_undone", "req": msg["req"], "op": msg["op"], "result": reply}));
        }
        "delete" => ws().delete(f("path")?)?,
        "preview" => preview(f("path")?, f("to")?, msg["asked"].as_u64().unwrap_or(0)).await?,
        "preview_drawn" => ws().preview_shown = true,
        "scroll_preview" => ws().scroll_preview(f("path")?, &msg["line"], &msg["col"])?,
        "cite" => {
            let mut result = cite(f("id")?, opt("path").unwrap_or(""), opt("key")).await?;
            (result["type"], result["req"]) = ("cite_result".into(), msg["req"].clone());
            send(result);
        }
        "prompt" => chat(f("text")?, opt("path"), opt("selection"), Plain::of(msg)).await,
        "add_rule" => {
            let rule = f("rule")?;
            ws().add_rule(rule)?;
            send(json!({"type": "rule_added", "rule": rule, "path": RULES}));
        }
        "cancel" => {
            stop_chat_plain();
            BRIDGE.cancel("chat").await
        }
        "apple_status" => send_apple().await,
        "permission" => BRIDGE.answer_permission(f("id")?, opt("option").map(String::from)),
        "set_agent" => start_agent(f("id")?).await?,
        "check_setup" => {
            let mut found = setup().await?;
            found["quiet"] = msg["quiet"].clone(); // the start page asks, and wants no dialog
            send(found);
        }
        "run_setup" => run_setup(f("id")?).await?,
        #[cfg(windows)]
        "setup_input" => setup_input(f("text")?)?,
        "stop_setup_run" => stop_setup_run(),
        #[cfg(target_os = "macos")]
        "open_site" => {
            let site = tool_site(f("id")?).ok_or("No site for that.")?;
            Command::new("open").arg(format!("https://{site}")).spawn().map_err(err)?;
        }
        "troubleshooting" => {
            #[cfg(target_os = "macos")]
            Command::new("open").arg(TROUBLESHOOTING).no_window().spawn().map_err(err)?;
            #[cfg(target_os = "linux")]
            Command::new("xdg-open").arg(TROUBLESHOOTING).no_window().spawn().map_err(err)?;
            // No browser helper here: cmd starts the one Windows opens links with.
            #[cfg(windows)]
            Command::new("cmd").args(["/c", "start", "", TROUBLESHOOTING]).no_window().spawn().map_err(err)?;
        }
        "set_option" => BRIDGE.set_option(f("kind")?, f("id")?, msg["value"].clone()).await?,
        "inline" => {
            let model = Plain::of(msg);
            // Apple's small model rewrites the text around the selection too when it has it.
            let (before, after) = if matches!(model, Some(Plain::Apple)) { ("", "") } else { (f("before")?, f("after")?) };
            let prompt = inline_prompt(f("path")?, &format!("{}\n{}", f("instruction")?, ws().rules()), f("selected")?, before, after);
            let text = match model {
                Some(model) => inline_plain(&model, prompt).await?,
                None => BRIDGE.inline(&prompt).await?,
            };
            send(json!({"type": "inline_result", "req": msg["req"], "text": text}));
        }
        "comment" => {
            let prompt = comment_prompt(f("voice")?, opt("brief").unwrap_or(""), f("path")?, f("document")?, f("paragraph")?, opt("thread").unwrap_or(""));
            let text = match Plain::of(msg) {
                Some(model) => comment_plain(&model, prompt).await?,
                None => BRIDGE.comment(&prompt).await?,
            };
            send(json!({"type": "comment_result", "req": msg["req"], "text": text}));
        }
        "complete" => {
            let prompt = complete_prompt(f("prompt")?, opt("path").unwrap_or(""), f("before")?, f("after")?);
            let text = match Plain::of(msg) {
                Some(model) => complete_plain(&model, prompt).await?,
                None => BRIDGE.complete(&prompt).await?,
            };
            send(json!({"type": "complete_result", "req": msg["req"], "text": text}));
        }
        "check" => {
            let prompt = check_prompt(&format!("{}\n{}", f("prompt")?, ws().rules()), opt("path").unwrap_or(""), f("text")?);
            let text = match Plain::of(msg) {
                Some(model) => check_plain(&model, prompt).await?,
                None => BRIDGE.check(&prompt).await?,
            };
            send(json!({"type": "check_result", "req": msg["req"], "text": text}));
        }
        "warm" => {
            if BRIDGE.running() {
                BRIDGE.session(f("kind")?).await?; // no agent yet: it warms up when the agent starts
            }
        }
        "restore" => ws().restore(msg["turn"].as_u64().ok_or("'turn' is missing")?)?,
        "export" => {
            let path = export(f("path")?, f("to")?).await?;
            send(json!({"type": "exported", "req": msg["req"], "path": path.map(|p| page(&p))}));
        }
        "reveal" => {
            let path = PathBuf::from(f("path")?);
            if !lock(&EXPORTED).contains(&path) {
                return Err("Only exported files open from here.".into());
            }
            let finder = msg["finder"].as_bool().unwrap_or(false);
            #[cfg(target_os = "macos")]
            Command::new("open").args(finder.then_some("-R")).arg(path).no_window().spawn().map_err(err)?;
            // Linux file managers share no "show this file": open its folder instead.
            #[cfg(target_os = "linux")]
            Command::new("xdg-open").arg(if finder { path.parent().unwrap_or(&path) } else { &path }).no_window().spawn().map_err(err)?;
            // Explorer opens it, or shows it chosen in its folder.
            #[cfg(windows)]
            Command::new("explorer").arg(if finder { format!("/select,{}", path.display()) } else { path.display().to_string() }).spawn().map_err(err)?;
        }
        _ => {}
    }
    Ok(())
}

// Requests that replace the page's open text. The page holds typing until one answers, with
// "done" or an error: a closed folder chooser answers too.
const REPLACING: [&str; 4] = ["open_file", "create", "open_folder", "new_project"];

async fn safe(msg: Value) {
    let t = msg["type"].as_str().unwrap_or("");
    match handle(&msg).await {
        // The message is for the writer: `op` says which request failed.
        Err(e) => send(json!({"type": "error", "message": e, "req": msg["req"], "op": t, "kind": msg["kind"]})),
        Ok(()) if REPLACING.contains(&t) && !msg["req"].is_null() => send(json!({"type": "done", "req": msg["req"]})),
        Ok(()) => {}
    }
    if t != "typed" {
        ws().keep_waiting();
    }
}

/// What a page that has just loaded shows first. Later changes come as they happen.
fn hello() {
    let mut agents: Vec<Value> = registry().into_iter().map(|a| json!({"id": a.id, "name": a.name})).collect();
    agents.sort_by_key(|a| a["name"].as_str().unwrap_or("").to_lowercase());
    let agent = BRIDGE.agent_id().unwrap_or(DEFAULT_AGENT.into());
    send(json!({"type": "hello", "agents": agents, "agent": agent}));
    tokio::spawn(send_apple());
    send(ws().state());
    // Whether the agent runs: an agent that failed before the page listened stays not running,
    // and the page still hears why.
    if BRIDGE.starting() {
        let name = find_agent(&agent).map_or(agent.clone(), |a| a.name);
        send(json!({"type": "status", "text": format!("Starting {name}...")}));
    } else {
        send(json!({"type": "agent", "id": agent, "ready": BRIDGE.running(), "error": BRIDGE.error()}));
    }
    for (kind, options) in BRIDGE.all_options() {
        send(json!({"type": "options", "kind": kind, "options": options}));
    }
    for question in BRIDGE.open_permissions() {
        send(question); // a reloaded page must still be able to answer
    }
}

/// A message from the page.
pub fn receive(msg: Value) {
    if let Some(inbox) = INBOX.get() {
        let _ = inbox.send(msg);
    }
}

/// Take the page's messages from now on. Opens `folder` first when given.
pub fn start(app: AppHandle, folder: Option<String>) {
    let _ = APP.set(app);
    let (tx, mut rx) = unbounded_channel::<Value>();
    let _ = INBOX.set(tx);
    tauri::async_runtime::spawn(async move {
        while let Some(mut msg) = rx.recv().await {
            if msg["type"] == "preview" {
                // Numbered in the order the page asked, before they run side by side.
                let mut w = ws();
                w.asked += 1;
                msg["asked"] = w.asked.into();
            }
            if matches!(msg["type"].as_str(), Some("save" | "smart_save" | "review" | "typed")) {
                safe(msg).await; // in order, so an older save or text never lands after a newer one
            } else {
                tokio::spawn(safe(msg));
            }
        }
    });
    if let Some(folder) = folder {
        receive(json!({"type": "open_folder", "path": folder}));
    }
}

/// The `quire://` address, for the preview frame: the Markdown and PDF viewers (built with the
/// page), the project's files (images in the Markdown preview) and the LaTeX PDF. One address,
/// so the viewers may read those files.
pub fn protocol(app: &AppHandle, path: &str) -> Response<Vec<u8>> {
    let path = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
    let file = if let Some(rel) = path.strip_prefix("/file/") {
        (!skipped(Path::new(rel))).then(|| ws().path(rel).ok()).flatten() // hidden files stay hidden
    } else if matches!(&*path, "/pdf" | "/docx" | "/html") {
        ws().built.as_ref().filter(|b| path[1..] == *b.to).map(|b| b.out.join(Path::new(&b.main).with_extension(b.to).file_name().unwrap()))
    } else {
        return match app.asset_resolver().get(path.into_owned()) {
            Some(asset) => Response::builder().header("content-type", asset.mime_type).body(asset.bytes).unwrap(),
            None => Response::builder().status(404).body(vec![]).unwrap(),
        };
    };
    let Some((file, bytes)) = file.and_then(|f| fs::read(&f).ok().map(|b| (f, b))) else {
        return Response::builder().status(404).body(vec![]).unwrap();
    };
    let kind = match file.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    };
    // "sandbox": a file opened on its own (an SVG, say) runs as no site and cannot run script.
    Response::builder()
        .header("content-type", kind)
        .header("content-security-policy", "sandbox")
        .header("cache-control", "no-store")
        .body(bytes)
        .unwrap()
}

/// Stop the agent and the preview, which run as their own processes.
pub fn shutdown() {
    let agent = BRIDGE.stop();
    ws().stop_preview();
    // Wait: an npx still downloading the agent would outlive Quire and keep its folder locked.
    for ending in agent {
        let _ = ending.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map<V: Clone>(pairs: &[(&str, V)]) -> BTreeMap<String, V> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    fn sample() -> BTreeMap<String, String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../sample");
        let mut out = BTreeMap::new();
        let mut todo = vec![root.clone()];
        while let Some(d) = todo.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    todo.push(p);
                } else if let Ok(t) = fs::read_to_string(&p) {
                    out.insert(p.strip_prefix(&root).unwrap().to_string_lossy().into_owned(), t);
                }
            }
        }
        out
    }

    fn spots(found: &[Value]) -> Vec<(String, String, u64, u64)> {
        found.iter().map(|f| (f["kind"].as_str().unwrap().into(), f["key"].as_str().unwrap().into(), f["line"].as_u64().unwrap(), f["col"].as_u64().unwrap())).collect()
    }

    /// Applies `rename_edits` to the texts, for the tests.
    fn renamed(texts: &BTreeMap<String, String>, home: &str, from: &str, to: &str) -> BTreeMap<String, String> {
        let mut out = texts.clone();
        out.extend(apply_rename(texts, &rename_edits(texts, home, from, to).unwrap(), from, to));
        out
    }

    fn planted() -> (BTreeMap<String, String>, Vec<String>) {
        let texts = map(&[
            ("main.typ", "#include \"chapters/one.typ\"\n#image(\"figures/plot.png\")\n#image(\"./figures/plot.png\")\n// #image(\"figures/plot.png\")\n```\n#image(\"figures/plot.png\")\n```\n#image(\"figures/plot2.png\")\n#image(\"/figures/plot.png\")".to_string()),
            ("chapters/one.typ", "#image(\"../figures/plot.png\")\n#image(\"../figures/plot2.png\")".to_string()),
            ("paper.tex", "\\documentclass{article}\n\\input{tex/two}\n\\includegraphics[width=3cm]{figures/plot}\n\\includegraphics{figures/plot2}\n% \\includegraphics{figures/plot}\n\\bibliography{lit/a,figures/plot}".to_string()),
            ("tex/two.tex", "% !TEX root = ../paper.tex\n\\includegraphics{figures/plot.png}".to_string()),
            ("notes.md", "![a](figures/plot.png)\n`![](figures/plot.png)`\n[site](https://x.org/figures/plot.png)\n{{< include chapters/one.typ >}}".to_string()),
        ]);
        let mut files: Vec<String> = texts.keys().cloned().collect();
        files.extend(["figures/plot.png".into(), "figures/plot2.png".into(), "lit/a.bib".into()]);
        (texts, files)
    }

    fn edits(old: &str, new: &str) -> Vec<(String, usize, String)> {
        let (texts, files) = planted();
        let main = |f: &str| if f == "tex/two.tex" { "paper.tex".into() } else { f.to_string() };
        let found = link_edits(&texts, &files, main, old, new);
        for e in &found {
            assert_eq!(&texts[&e.file][e.range.0..e.range.1].is_empty(), &false);
        }
        found.into_iter().map(|e| (e.file, e.line, e.text)).collect()
    }

    #[test]
    fn link_edits_for_a_renamed_file_and_a_moved_folder() {
        let s = |f: &str, l: usize, t: &str| (f.to_string(), l, t.to_string());
        assert_eq!(
            edits("figures/plot.png", "figures/results.png"),
            vec![s("chapters/one.typ", 0, "../figures/results.png"), s("main.typ", 1, "figures/results.png"), s("main.typ", 2, "./figures/results.png"),
                 s("main.typ", 8, "/figures/results.png"), s("notes.md", 0, "figures/results.png"), s("paper.tex", 2, "figures/results"), s("tex/two.tex", 1, "figures/results.png")]
        );
        let tex = edits("figures/plot.png", "pics/plot.png");
        assert!(tex.contains(&s("paper.tex", 2, "pics/plot")) && tex.contains(&s("tex/two.tex", 1, "pics/plot.png")), "{tex:?}");
        // Moving a folder: references into it follow, and so do paths a moved document wrote.
        let moved = edits("figures", "media/img");
        assert!(moved.contains(&s("main.typ", 1, "media/img/plot.png")) && moved.contains(&s("paper.tex", 2, "media/img/plot")), "{moved:?}");
        assert!(!moved.iter().any(|e| e.2.contains("plot2") && e.0 == "main.typ" && e.1 != 7), "{moved:?}");
        let chapter = edits("chapters", "ch/deep");
        assert_eq!(chapter, vec![s("chapters/one.typ", 0, "../../figures/plot.png"), s("chapters/one.typ", 1, "../../figures/plot2.png"), s("main.typ", 0, "ch/deep/one.typ"), s("notes.md", 3, "ch/deep/one.typ")]);
    }

    #[test]
    fn rename_updates_links_as_one_undoable_operation() {
        let dir = std::env::temp_dir().join(format!("quire-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (texts, _) = planted();
        let mut texts = texts;
        texts.insert("notes.md".into(), "![a](figures/plot.png)\n![b](my%20fig.png)".into());
        for (rel, text) in &texts {
            fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
            fs::write(dir.join(rel), text).unwrap();
        }
        for pic in ["figures/plot.png", "figures/plot2.png", "my fig.png"] {
            fs::create_dir_all(dir.join(pic).parent().unwrap()).unwrap();
            fs::write(dir.join(pic), b"png").unwrap();
        }
        fs::create_dir_all(dir.join("lit")).unwrap();
        fs::write(dir.join("lit/a.bib"), "").unwrap();
        let mut w = Workspace { root: Some(dir.canonicalize().unwrap()), known: texts.clone(), ..Default::default() };
        let disk = |f: &str| fs::read_to_string(dir.join(f)).unwrap();
        let heard = |from: &str, to: &str| lock(&SENT).iter().rev().find(|m| m["type"] == "renamed" && m["from"] == from && m["to"] == to).cloned().unwrap();
        // Unsaved typing in one referencing file: that file is left alone and listed with its line.
        w.typed_text.insert("chapters/one.typ".into(), "typing".into());
        w.rename("figures/plot.png", "figures/results.png", &json!(7)).unwrap();
        let reply = heard("figures/plot.png", "figures/results.png");
        assert_eq!((reply["req"].clone(), reply["links"].clone(), reply["files"].clone()), (json!(7), json!(6), json!(4)), "{reply}");
        assert_eq!(reply["skipped"], json!(["chapters/one.typ:1"]));
        assert_eq!(disk("chapters/one.typ"), texts["chapters/one.typ"], "nothing overwritten");
        assert!(disk("main.typ").contains("figures/results.png") && disk("main.typ").contains("figures/plot2.png"));
        assert!(!dir.join("figures/plot.png").exists() && dir.join("figures/results.png").exists());
        assert_eq!(w.baseline["main.typ"], texts["main.typ"], "the change is there to review");
        // One undo puts back the name and the links.
        let op = reply["op"].as_u64().unwrap();
        let after = w.known.clone();
        let (back, _) = w.undo_operation(op).unwrap();
        assert_eq!(back.len(), 4);
        assert!(dir.join("figures/plot.png").exists() && !dir.join("figures/results.png").exists());
        for f in ["main.typ", "paper.tex", "tex/two.tex", "notes.md"] {
            assert_eq!((disk(f), &w.known[f]), (texts[f].clone(), &texts[f]), "{f}");
        }
        assert!(w.undo_operation(op).unwrap_err().contains("already undone"));
        if let Ok(out) = std::env::var("QUIRE_DUMP") {
            fs::write(format!("{out}/links-reply.json"), reply.to_string()).unwrap();
            fs::write(format!("{out}/links-state.json"), w.state().to_string()).unwrap();
            fs::write(format!("{out}/links-undo.json"), json!({"type": "operation_undone", "op": op, "result": {"ok": true, "restored": back, "skipped": Vec::<String>::new()}}).to_string()).unwrap();
            fs::write(format!("{out}/links-before-files.json"), json!(texts).to_string()).unwrap();
            fs::write(format!("{out}/links-after-files.json"), json!(after).to_string()).unwrap();
        }
        // A percent-encoded Markdown path is not guessed at: it is listed for the writer.
        w.typed_text.clear();
        w.rename("my fig.png", "fig.png", &json!(8)).unwrap();
        let reply = heard("my fig.png", "fig.png");
        assert_eq!((reply["links"].clone(), reply["op"].clone(), reply["skipped"].clone()), (json!(0), Value::Null, json!(["notes.md:2"])));
        assert_eq!(disk("notes.md"), texts["notes.md"]);
        // A LaTeX chapter moves: the root \input of it follows, its own paths (counted from the root) stay,
        // and its "% !TEX root" line is counted from the chapter, so it follows.
        w.rename("tex/two.tex", "tex/deep/two.tex", &json!(9)).unwrap();
        assert!(disk("paper.tex").contains("\\input{tex/deep/two}"));
        assert_eq!(disk("tex/deep/two.tex"), texts["tex/two.tex"].replace("../paper.tex", "../../paper.tex"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_label_changes_definitions_and_uses_only() {
        let mut t = BTreeMap::new();
        t.insert("a.tex".to_string(), "\\label{sec:intro} \\label{sec:introduction}\n\\ref{sec:intro} \\cref{x,sec:intro,sec:introduction}\n% \\ref{sec:intro}\n\\cite{sec:intro} http://x/sec:intro".to_string());
        t.insert("b.typ".to_string(), "= H <sec:intro>\nsee @sec:intro and #ref(<sec:intro>) and @sec:introduction\n`@sec:intro` // @sec:intro\n#link(\"http://e/sec:intro\")\n```\n<sec:intro>\n```".to_string());
        t.insert("c.qmd".to_string(), "# H {#sec-a}\nSee @sec-a and @sec-ab.\n<!-- @sec-a -->".to_string());
        t.insert("d.tex".to_string(), "\\label{a}".to_string());
        let tex = renamed(&t, "a.tex", "sec:intro", "sec:start");
        assert_eq!(tex["a.tex"], "\\label{sec:start} \\label{sec:introduction}\n\\ref{sec:start} \\cref{x,sec:start,sec:introduction}\n% \\ref{sec:intro}\n\\cite{sec:intro} http://x/sec:intro");
        assert_eq!(tex["b.typ"], t["b.typ"], "a LaTeX rename does not touch Typst");
        assert!(missing(&tex).iter().all(|m| m["key"] != "sec:start"), "no new reference points nowhere");
        let typ = renamed(&t, "b.typ", "sec:intro", "sec:begin");
        assert_eq!(typ["b.typ"], "= H <sec:begin>\nsee @sec:begin and #ref(<sec:begin>) and @sec:introduction\n`@sec:intro` // @sec:intro\n#link(\"http://e/sec:intro\")\n```\n<sec:intro>\n```");
        let qmd = renamed(&t, "c.qmd", "sec-a", "sec-b");
        assert_eq!(qmd["c.qmd"], "# H {#sec-b}\nSee @sec-b and @sec-ab.\n<!-- @sec-a -->");
        // A one-letter label is found by name, not inside "label".
        assert_eq!(renamed(&t, "d.tex", "a", "b")["d.tex"], "\\label{b}");
        for (to, bad) in [("sec:introduction", "already exists"), ("", "not a valid"), ("two words", "not a valid"), ("sec:intro", "already its name")] {
            assert!(rename_edits(&t, "a.tex", "sec:intro", to).unwrap_err().contains(bad), "{to}");
        }
        assert!(rename_edits(&t, "a.tex", "nope", "x").is_err());
    }

    #[test]
    fn rename_label_writes_for_review_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("quire-rename-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let before = sample();
        for (rel, text) in &before {
            fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
            fs::write(dir.join(rel), text).unwrap();
        }
        let mut w = Workspace { root: Some(dir.canonicalize().unwrap()), known: before.clone(), ..Default::default() };
        // A file changed on disk since the editor read it: nothing is written anywhere.
        fs::write(dir.join("main.typ"), format!("{}\nmore", before["main.typ"])).unwrap();
        let refused = w.rename_label("main.typ", "timeline", "schedule").unwrap_err();
        assert_eq!(refused, "main.typ changed on disk; open it and try again.");
        fs::write(dir.join("main.typ"), &before["main.typ"]).unwrap();
        // Unsaved typing in a file the rename would change: refused as well.
        w.typed_text.insert("main.typ".into(), "typing".into());
        assert!(w.rename_label("main.typ", "timeline", "schedule").unwrap_err().contains("not saved yet"));
        w.typed_text.clear();
        for f in before.keys() {
            assert_eq!(fs::read_to_string(dir.join(f)).unwrap(), before[f], "{f} untouched after a refusal");
        }
        let (files, places) = w.rename_label("main.typ", "timeline", "schedule").unwrap();
        assert_eq!((files, places), (1, 2), "the definition and its one use");
        let after = fs::read_to_string(dir.join("main.typ")).unwrap();
        assert_eq!(after, before["main.typ"].replace("<timeline>", "<schedule>").replace("@timeline", "@schedule"));
        assert_eq!(w.known["main.typ"], after);
        assert_eq!(w.baseline["main.typ"], before["main.typ"], "Reject all brings back the exact old text");
        assert_eq!(fs::read_to_string(dir.join("latex/main.tex")).unwrap(), before["latex/main.tex"], "another language is left alone");
        let (labels, nowhere, _) = references(&w.known);
        let uses = |name: &str| labels.iter().find(|l| l["name"] == name).map(|l| l["refs"].as_u64().unwrap());
        assert_eq!((uses("schedule"), uses("timeline")), (Some(1), None));
        assert!(nowhere.is_empty());
        if let Ok(out) = std::env::var("QUIRE_DUMP") {
            let reply = json!({"type": "label_renamed", "from": "timeline", "to": "schedule", "result": {"ok": true, "files": files, "places": places, "op": w.next_operation, "paths": w.operations.last().map_or(vec![], |o| o.files.keys().cloned().collect::<Vec<_>>())}});
            fs::write(format!("{out}/rename-reply.json"), reply.to_string()).unwrap();
            fs::write(format!("{out}/rename-folder.json"), w.state().to_string()).unwrap();
            fs::write(format!("{out}/rename-files.json"), json!(w.known).to_string()).unwrap();
            fs::write(format!("{out}/rename-before-files.json"), json!(before).to_string()).unwrap();
            let refused = json!({"type": "label_renamed", "from": "timeline", "to": "schedule", "result": {"ok": false, "error": refused}});
            fs::write(format!("{out}/rename-refused.json"), refused.to_string()).unwrap();
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn references_that_point_nowhere() {
        let mut texts = sample();
        assert!(!texts.is_empty());
        assert_eq!(missing(&texts), Vec::<Value>::new(), "the sample has no broken reference");

        // Planted mistakes, with a linked .bib for the citations.
        texts.insert("refs.bib".into(), "@article{known2020, title={T}}\n@book{other, title={U}}".into());
        texts.get_mut("latex/main.tex").unwrap().push_str("\nSee \\ref{sec:nope}, \\cref{sec:starter,fig:lost} \\citep{nobody2020,known2020}.\n");
        texts.get_mut("main.typ").unwrap().push_str("\nAlso @nowhere and @known2020 and #cite(<ghost>).\n");
        texts.get_mut("quarto/report.qmd").unwrap().push_str("\nSee @fig-missing and [@known2020; @unknown].\n");
        let found = spots(&missing(&texts));
        let has = |k: &str, key: &str| found.iter().any(|f| f.0 == k && f.1 == key);
        assert!(has("ref", "sec:nope") && has("ref", "fig:lost") && has("cite", "nobody2020"));
        assert!(has("ref", "nowhere") && has("ref", "ghost") && has("ref", "fig-missing") && has("cite", "unknown"));
        assert_eq!(found.len(), 7, "{found:?}");
        let (_, _, cites) = references(&texts);
        assert!(cites.contains(&"known2020".to_string()) && cites.contains(&"other".to_string()) && !cites.contains(&"unknown".to_string()), "{cites:?}");
        assert!(cites.windows(2).all(|w| w[0] < w[1]), "sorted, no repeats");
        if let Ok(dir) = std::env::var("QUIRE_DUMP") {
            let state = |t: &BTreeMap<String, String>| {
                let (labels, missing, cites) = references(t);
                json!({"type": "folder", "labels": labels, "missing": missing, "cites": cites})
            };
            fs::write(format!("{dir}/planted.json"), state(&texts).to_string()).unwrap();
            fs::write(format!("{dir}/planted-files.json"), json!(texts).to_string()).unwrap();
            let mut fixed = texts.clone();
            fixed.insert("main.typ".into(), texts["main.typ"].replace("@nowhere", "@timeline"));
            fs::write(format!("{dir}/planted-fixed.json"), state(&fixed).to_string()).unwrap();
            fs::write(format!("{dir}/intact.json"), state(&sample()).to_string()).unwrap();
        }
        // Column of the second key of a list, counted in characters.
        let lost = found.iter().find(|f| f.1 == "fig:lost").unwrap();
        let line = texts["latex/main.tex"].split('\n').nth(lost.2 as usize).unwrap();
        assert_eq!(&line[lost.3 as usize..lost.3 as usize + 8], "fig:lost");
    }

    #[test]
    fn missing_is_never_a_guess() {
        let quiet = |pairs: &[(&str, &str)]| {
            let texts: BTreeMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            missing(&texts)
        };
        // E-mails, strings, comments, raw text and math.
        assert!(quiet(&[("a.typ", "mail me@site.org, #import \"@preview/x:1.0.0\": y\n// @gone\n`@raw` $@m$")]).is_empty());
        // Citations with no bibliography to judge them by.
        assert!(quiet(&[("a.tex", "\\cite{x} \\nocite{*}"), ("b.qmd", "As [@smith2020] said.")]).is_empty());
        // A bibliography this cannot read: Typst @key may be a citation.
        assert!(quiet(&[("a.typ", "@smith\n#bibliography(\"refs.yml\")")]).is_empty());
        // \bibitem entries are keys; cleveref lists and cite options; Quarto cross-refs are judged.
        assert!(quiet(&[("a.tex", "\\begin{thebibliography}{9}\\bibitem{k1} A\\end{thebibliography} \\cite[p.~3]{k1} \\label{a}\\label{b} \\cref{a, b}")]).is_empty());
        assert_eq!(quiet(&[("a.qmd", "@fig-x and [@smith]")]).len(), 1);
    }

    #[test]
    fn missing_time_on_200_files() {
        let texts: BTreeMap<String, String> = (0..200)
            .map(|i| (format!("ch{i}.typ"), format!("= Chapter {i} <c{i}>\n{}", "Text with @c1 and a #link(<c2>)[x] and $x < y$.\n".repeat(150))))
            .collect();
        let (mut with, mut without) = (vec![], vec![]);
        for _ in 0..5 {
            let t = Instant::now();
            let (found, _) = scan(&texts);
            without.push(t.elapsed());
            let t = Instant::now();
            let (l, m, _) = references(&texts);
            with.push(t.elapsed());
            assert!(m.is_empty() && !l.is_empty() && !found.is_empty());
        }
        eprintln!("200 files, {} bytes: scan alone {without:?}, labels+missing {with:?}", texts.values().map(String::len).sum::<usize>());
    }

    #[test]
    fn file_errors_have_no_os_codes() {
        let gone = std::io::Error::from_raw_os_error(2);
        assert!(err(gone).contains("moved or deleted"));
        let other = std::io::Error::from_raw_os_error(21); // is a directory
        assert!(!err(other).contains("os error"));
    }

    #[test]
    fn quarto_output() {
        let doc = Path::new("/q/report.qmd");
        assert!(!super::quarto_output(Path::new("/q/report.typ"))); // nothing renders yet
        let rendering = Rendering::start(doc);
        for p in ["/q/report.typ", "/q/report.docx", "/q/report.knit.md", "/q/report_files/libs/a.js"] {
            assert!(super::quarto_output(Path::new(p)), "{p}");
        }
        for p in ["/q/report.qmd", "/q/report.bib", "/q/other.typ", "/q/sub/report.typ", "/q/reports.typ"] {
            assert!(!super::quarto_output(Path::new(p)), "{p}");
        }
        drop(rendering);
        assert!(super::quarto_output(Path::new("/q/report.typ"))); // still, for a moment
    }

    #[test]
    fn picture_files() {
        assert_eq!(unbase64("aGVsbG8gd29ybGQ="), Some(b"hello world".to_vec()));
        assert_eq!((unbase64("TWE="), unbase64("TQ=="), unbase64("")), (Some(b"Ma".to_vec()), Some(b"M".to_vec()), Some(vec![])));
        assert_eq!(unbase64("a$b"), None);
        let dir = std::env::temp_dir().join(format!("quire-pictures-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let html = dir.join("main.html");
        fs::write(&html, r#"<img src="data:image/png;base64,aGk="><img src="data:image/svg+xml;base64,PHN2Zz4="><img src="a.png">"#).unwrap();
        super::picture_files(&html).unwrap();
        let (png, svg) = (dir.join("main.1.png"), dir.join("main.2.svg"));
        let want = format!(r#"<img src="{}"><img src="{}"><img src="a.png">"#, png.display(), svg.display());
        assert_eq!(fs::read_to_string(&html).unwrap(), want);
        assert_eq!((fs::read(&png).unwrap(), fs::read_to_string(&svg).unwrap()), (b"hi".to_vec(), "<svg>".into()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_all_matches_what_search_finds() {
        let text = "Yeast rises\r\nno yeasty here, yeast \u{1F600} yeast\n";
        assert_eq!(replace_all(text, "yeast", false, false, "flour"), ("flour rises\r\nno floury here, flour \u{1F600} flour\n".to_string(), 4));
        assert_eq!(replace_all(text, "yeast", true, true, "x$0"), ("Yeast rises\r\nno yeasty here, x$0 \u{1F600} x$0\n".to_string(), 2));
        assert_eq!(replace_all(text, "", false, false, "x"), (text.to_string(), 0));
        let w = Workspace { known: map(&[("a", text.to_string())]), ..Default::default() };
        assert_eq!(w.find("yeast", false, true, 99, None).0.len(), replace_all(text, "yeast", false, true, "").1);
    }

    #[test]
    fn every_write_keeps_the_text_it_replaces() {
        let tmp = std::env::temp_dir().join(format!("quire-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let (dir, store) = (tmp.join("project"), tmp.join("store"));
        fs::create_dir_all(&dir).unwrap();
        let before = map(&[("a.md", "yeast one".to_string()), ("b.md", "yeast two".to_string())]);
        for (rel, text) in &before {
            fs::write(dir.join(rel), text).unwrap();
        }
        let mut w = Workspace { root: Some(dir.canonicalize().unwrap()), known: before.clone(), history: Some(store), ..Default::default() };
        let texts = |w: &Workspace, rel: &str| w.versions(rel).iter().map(|v| v["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        // The editor's save is routine typing: two saves inside the gap keep one version.
        w.save("a.md", "yeast edit1", None).unwrap();
        w.save("a.md", "yeast edit2", None).unwrap();
        assert_eq!(texts(&w, "a.md"), ["yeast one"]);
        // A replace across files keeps each file's text, even right after a routine version.
        let ops = |w: &Workspace| w.operations.last().map(|o| o.id);
        w.replace_in_project("yeast", true, true, "flour", &[("a.md".into(), 1), ("b.md".into(), 1)]).unwrap();
        assert_eq!(texts(&w, "a.md"), ["yeast edit2", "yeast one"]);
        assert_eq!(texts(&w, "b.md"), ["yeast two"]);
        // Undoing it keeps what the undo replaces.
        w.undo_operation(ops(&w).unwrap()).unwrap();
        assert_eq!(texts(&w, "a.md")[0], "flour edit2");
        // A change by the agent or another program.
        w.external("b.md", "agent text".into());
        assert_eq!(texts(&w, "b.md")[0], "yeast two");
        // A label rename.
        fs::write(dir.join("l.typ"), "= A <sec:a>\n@sec:a").unwrap();
        w.known.insert("l.typ".into(), "= A <sec:a>\n@sec:a".into());
        w.rename_label("l.typ", "sec:a", "sec:b").unwrap();
        assert_eq!(texts(&w, "l.typ"), ["= A <sec:a>\n@sec:a"]);
        // Restoring a turn keeps the agent's text it removes.
        w.turn = 1;
        w.external("b.md", "agent two".into());
        w.restore(1).unwrap();
        assert_eq!(texts(&w, "b.md")[0], "agent two");
        // The editor's text right before a restore, as the page sends it.
        w.keep("a.md", "typed but not saved", true);
        assert_eq!(texts(&w, "a.md")[0], "typed but not saved");
        if let Ok(out) = std::env::var("QUIRE_DUMP") {
            // What the page hears for "File history" on a.md (with these versions), and on a file with none.
            fs::write(format!("{out}/history-reply.json"), json!({"type": "history", "req": 1, "path": "a.md", "versions": w.versions("a.md")}).to_string()).unwrap();
            fs::write(format!("{out}/history-empty.json"), json!({"type": "history", "req": 1, "path": "a.md", "versions": w.versions("none.md")}).to_string()).unwrap();
        }
        // A renamed file takes its history along.
        let old = texts(&w, "a.md");
        w.rename("a.md", "c.md", &json!(1)).unwrap();
        assert_eq!((texts(&w, "c.md"), texts(&w, "a.md")), (old, Vec::<String>::new()));
        // Nothing in the project folder but the writer's files.
        let mut names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["b.md", "c.md", "l.typ"]);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn undo_operation_restores_untouched_files_once() {
        let dir = std::env::temp_dir().join(format!("quire-undo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let before = map(&[("a.md", "yeast and yeast".to_string()), ("b.md", "yeast".to_string()), ("c.md", "yeast\nlate".to_string()), ("d.md", "bread".to_string())]);
        for (rel, text) in &before {
            fs::write(dir.join(rel), text).unwrap_or_else(|_| {
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join(rel), text).unwrap()
            });
        }
        let mut w = Workspace { root: Some(dir.canonicalize().unwrap()), known: before.clone(), ..Default::default() };
        let all = |w: &mut Workspace| w.replace_in_project("yeast", true, true, "flour", &[("a.md".into(), 2), ("b.md".into(), 1), ("c.md".into(), 1)]).unwrap();
        let disk = |f: &str| fs::read_to_string(dir.join(f)).unwrap();
        // Everything untouched: byte for byte back, no review marks left, a second undo refused.
        all(&mut w);
        let id = w.next_operation;
        let after_all = w.known.clone();
        let result = w.undo_operation(id);
        let dump = std::env::var("QUIRE_DUMP").ok();
        let reply = |r: &Result<(Vec<String>, Vec<String>), String>| match r {
            Ok((restored, skipped)) => json!({"type": "operation_undone", "op": id, "result": {"ok": true, "restored": restored, "skipped": skipped}}),
            Err(error) => json!({"type": "operation_undone", "op": id, "result": {"ok": false, "error": error}}),
        };
        if let Some(out) = &dump {
            fs::write(format!("{out}/undo-ok.json"), reply(&result).to_string()).unwrap();
            fs::write(format!("{out}/undo-before-files.json"), json!(before).to_string()).unwrap();
            fs::write(format!("{out}/undo-after-files.json"), json!(after_all).to_string()).unwrap();
        }
        let (back, skipped) = result.unwrap();
        assert_eq!((back.len(), skipped.len()), (3, 0));
        for f in before.keys() {
            assert_eq!((disk(f), &w.known[f]), (before[f].clone(), &before[f]), "{f}");
        }
        assert!(w.baseline.is_empty(), "restored files are no longer for review");
        let twice = w.undo_operation(id);
        if let Some(out) = &dump {
            fs::write(format!("{out}/undo-twice.json"), reply(&twice).to_string()).unwrap();
        }
        assert!(twice.unwrap_err().contains("already undone"));
        // A file edited since is left as it is and named; the others come back.
        all(&mut w);
        let id = w.next_operation;
        fs::write(dir.join("c.md"), "flour\nlate!").unwrap();
        w.known.insert("c.md".into(), "flour\nlate!".into());
        w.typed_text.insert("b.md".into(), "flour, typing".into());
        let result = w.undo_operation(id);
        if let Some(out) = &dump {
            fs::write(format!("{out}/undo-skip.json"), reply(&result).to_string()).unwrap();
        }
        let (back, skipped) = result.unwrap();
        assert_eq!((back, skipped), (vec!["a.md".to_string()], vec!["b.md".to_string(), "c.md".to_string()]), "typing in b.md counts as a change");
        assert_eq!((disk("a.md"), disk("b.md"), disk("c.md")), (before["a.md"].clone(), "flour".to_string(), "flour\nlate!".to_string()));
        assert!(w.baseline.get("a.md").is_none() && w.baseline.contains_key("b.md"));
        // None can be restored: nothing is written and the operation is kept for retry.
        for (f, text) in &before {
            fs::write(dir.join(f), text).unwrap();
        }
        (w.known, w.baseline) = (before.clone(), BTreeMap::new());
        w.typed_text.clear();
        all(&mut w);
        for f in ["a.md", "b.md", "c.md"] {
            fs::write(dir.join(f), "other").unwrap();
        }
        let id = w.next_operation;
        let result = w.undo_operation(id);
        if let Some(out) = &dump {
            fs::write(format!("{out}/undo-refused.json"), reply(&result).to_string()).unwrap();
        }
        let refused = result.unwrap_err();
        assert!(refused.starts_with("Nothing was undone: a.md, b.md, c.md"), "{refused}");
        assert_eq!(disk("a.md"), "other");
        // An earlier review baseline survives the undo; a partial Accept does not block it.
        fs::write(dir.join("d.md"), "bread").unwrap();
        let mut w = Workspace { root: Some(dir.canonicalize().unwrap()), known: map(&[("d.md", "bread".to_string())]), ..Default::default() };
        w.external("d.md", "bread bread".into()); // an agent change, base "bread"
        fs::write(dir.join("d.md"), "bread bread").unwrap();
        w.replace_in_project("bread", true, true, "toast", &[("d.md".into(), 2)]).unwrap();
        w.baseline.insert("d.md".into(), "toast bread".into()); // the writer accepted part of it
        w.undo_operation(w.next_operation).unwrap();
        assert_eq!((disk("d.md"), w.baseline["d.md"].as_str()), ("bread bread".to_string(), "bread"), "back to the agent change, still for review");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_in_project_writes_for_review_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("quire-replace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let before = map(&[("a.typ", "Yeast rises\nyeast yeasty caf\u{e9} \u{1F600} yeast".to_string()), ("b/c.tex", "yeast".to_string()), ("d.md", "bread".to_string())]);
        for (rel, text) in &before {
            fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
            fs::write(dir.join(rel), text).unwrap();
        }
        let mut w = Workspace { root: Some(dir.canonicalize().unwrap()), known: before.clone(), ..Default::default() };
        let shown = vec![("a.typ".to_string(), 2), ("b/c.tex".to_string(), 1)]; // match case, whole word
        let untouched = |w: &Workspace, why: &str| {
            for f in before.keys() {
                assert_eq!(fs::read_to_string(dir.join(f)).unwrap(), before[f], "{f}: {why}");
                assert_eq!(w.known[f], before[f], "{f}: {why}");
            }
            assert!(w.baseline.is_empty(), "{why}");
        };
        let stale = [("a.typ".to_string(), 3), ("b/c.tex".to_string(), 1)];
        assert!(w.replace_in_project("yeast", true, true, "flour", &stale).unwrap_err().contains("a.typ changed since you searched"));
        assert!(w.replace_in_project("yeast", true, true, "flour", &[("d.md".to_string(), 1)]).unwrap_err().contains("d.md changed since"));
        assert!(w.replace_in_project("yeast", true, true, "flour", &[("gone.md".to_string(), 1)]).unwrap_err().contains("gone.md changed since"));
        assert!(w.replace_in_project("zzz", true, true, "x", &[]).unwrap_err().contains("not found"));
        untouched(&w, "stale counts");
        fs::write(dir.join("b/c.tex"), "yeast!").unwrap();
        assert_eq!(w.replace_in_project("yeast", true, true, "flour", &shown).unwrap_err(), "b/c.tex changed on disk; open it and try again. Nothing was replaced.");
        fs::write(dir.join("b/c.tex"), "yeast").unwrap();
        w.typed_text.insert("a.typ".into(), "typing".into());
        assert!(w.replace_in_project("yeast", true, true, "flour", &shown).unwrap_err().contains("not saved yet"));
        w.typed_text.clear();
        untouched(&w, "disk change and typing");
        // The second file cannot be written: the first goes back to how it was.
        let mut read_only = fs::metadata(dir.join("b/c.tex")).unwrap().permissions();
        read_only.set_readonly(true);
        fs::set_permissions(dir.join("b/c.tex"), read_only.clone()).unwrap();
        let failed = w.replace_in_project("yeast", true, true, "flour", &shown).unwrap_err();
        assert!(failed.starts_with("b/c.tex was not changed") && failed.ends_with("Nothing was replaced."), "{failed}");
        untouched(&w, "a failed write");
        #[allow(clippy::permissions_set_readonly_false)]
        read_only.set_readonly(false);
        fs::set_permissions(dir.join("b/c.tex"), read_only).unwrap();
        // One file's Replace leaves the others alone.
        assert_eq!(w.replace_in_project("yeast", true, true, "flour", &shown[1..]), Ok((1, 1)));
        assert_eq!((fs::read_to_string(dir.join("a.typ")).unwrap(), fs::read_to_string(dir.join("b/c.tex")).unwrap()), (before["a.typ"].clone(), "flour".to_string()));
        assert_eq!(w.replace_in_project("yeast", true, true, "flour", &shown[..1]), Ok((1, 2)));
        assert_eq!(fs::read_to_string(dir.join("a.typ")).unwrap(), "Yeast rises\nflour yeasty caf\u{e9} \u{1F600} flour");
        assert_eq!(w.known["a.typ"], fs::read_to_string(dir.join("a.typ")).unwrap());
        assert_eq!((&w.baseline["a.typ"], &w.baseline["b/c.tex"]), (&before["a.typ"], &before["b/c.tex"]), "Reject all brings back the exact old text");
        assert!(!w.baseline.contains_key("d.md"));
        if let Ok(out) = std::env::var("QUIRE_DUMP") {
            let reply = |result: Value| json!({"type": "replace_result", "result": result}).to_string();
            fs::write(format!("{out}/replace-ok.json"), reply(json!({"ok": true, "files": 2, "places": 3}))).unwrap();
            fs::write(format!("{out}/replace-refused.json"), reply(json!({"ok": false, "error": "b/c.tex changed on disk; open it and try again. Nothing was replaced."}))).unwrap();
            fs::write(format!("{out}/replace-before-files.json"), json!(before).to_string()).unwrap();
            fs::write(format!("{out}/replace-after-files.json"), json!(w.known).to_string()).unwrap();
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_finds_text_across_files() {
        let mut w = Workspace { known: map(&[("a.typ", "Yeast rises\r\nno yeasty here, yeast".to_string()), ("b/c.tex", "caf\u{e9} \u{1F600} yeast".to_string()), ("d.md", "bread".to_string())]), ..Default::default() };
        let cols = |(h, _): (Vec<Value>, bool)| h.iter().map(|x| (x["path"].as_str().unwrap().to_string(), x["line"].as_u64().unwrap(), x["col"].as_u64().unwrap())).collect::<Vec<_>>();
        let all = cols(w.find("yeast", false, false, 99, None));
        assert_eq!(all, [("a.typ".into(), 0, 0), ("a.typ".into(), 1, 3), ("a.typ".into(), 1, 16), ("b/c.tex".into(), 0, 8)]); // emoji counts 2 in UTF-16
        assert_eq!(cols(w.find("yeast", true, false, 99, None)).len(), 3); // match case drops "Yeast"
        assert_eq!(cols(w.find("yeast", false, true, 99, None)).len(), 3); // whole word drops "yeasty"
        assert_eq!(w.find("yeast", false, false, 2, None), (w.find("yeast", false, false, 2, None).0, true)); // capped
        assert!(w.find("", false, false, 9, None).0.is_empty() && w.find("zzz", false, false, 9, None).0.is_empty());
        w.typed_text.insert("d.md".into(), "unsaved yeast".into()); // typed text wins over disk
        assert_eq!(cols(w.find("yeast", false, false, 99, None)).last().unwrap(), &("d.md".to_string(), 0, 8));
        assert_eq!(cols(w.find("fresh", false, false, 99, Some(("d.md", "x fresh")))), [("d.md".to_string(), 0, 2)]); // the open buffer wins over typed text
    }

    #[test]
    fn typed() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let (tx, mut rx) = unbounded_channel();
        let mut w = Workspace { root: Some(root.clone()), known: map(&[("a.typ", "disk".to_string())]), control: Some(tx), ..Default::default() };
        let file = root.join("a.typ").to_string_lossy().into_owned();
        w.typed("a.typ", "typed").unwrap();
        assert_eq!(rx.try_recv().unwrap(), json!({"event": "updateMemoryFiles", "files": {&file: "typed"}}).to_string());
        w.external("a.typ", "disk".into()); // the disk as the editor last saved it: the typed text stays
        assert!(rx.try_recv().is_err());
        w.external("a.typ", "agent".into()); // someone else wrote it: the preview reads the disk
        assert_eq!(rx.try_recv().unwrap(), json!({"event": "removeMemoryFiles", "files": [&file]}).to_string());
        w.external("a.typ", "agent again".into());
        assert!(rx.try_recv().is_err()); // it already does
        w.control = None; // Word/HTML previews still have a diagnostic overlay.
        w.typed("a.typ", "unsaved").unwrap();
        w.forget("a.typ", Some("renamed.typ"));
        assert!(!w.typed_text.contains_key("a.typ"), "a renamed file must not survive in the diagnostic overlay");
    }

    #[test]
    fn pictures_go_to_figures_safely() {
        let dir = std::env::temp_dir().join(format!("quire-img-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (root, out) = (dir.join("proj"), dir.join("outside"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&out).unwrap();
        let root = root.canonicalize().unwrap();
        let out = out.canonicalize().unwrap();
        let mut w = Workspace { root: Some(root.clone()), ..Default::default() };
        let png = [0x89, b'P', b'N', b'G'];
        // A name that is taken gets -2, -3; the first file is untouched.
        assert_eq!(w.paste_image("results.png", "image/png", &png).unwrap(), "figures/results.png");
        fs::write(root.join("figures/results.png"), "mine").unwrap();
        assert_eq!(w.paste_image("results.png", "image/png", &png).unwrap(), "figures/results-2.png");
        assert_eq!(w.paste_image("results.png", "image/png", &png).unwrap(), "figures/results-3.png");
        assert_eq!(fs::read_to_string(root.join("figures/results.png")).unwrap(), "mine");
        // Spaces, accents and symbols; a pasted screenshot with no usable name.
        assert_eq!(w.paste_image("Gráfico final (v2).PNG", "image/png", &png).unwrap(), "figures/grafico-final-v2.png");
        assert_eq!(w.paste_image("日本語.png", "image/png", &png).unwrap(), "figures/image.png");
        assert_eq!(w.paste_image("", "image/jpeg", &png).unwrap(), "figures/image.jpg");
        // Not a picture, and too big: refused in plain words, nothing written.
        let before = fs::read_dir(root.join("figures")).unwrap().count();
        assert!(w.paste_image("a.zip", "application/zip", &png).unwrap_err().contains("not a picture"));
        let big = vec![0u8; MAX_IMAGE as usize + 1];
        assert!(w.paste_image("big.png", "image/png", &big).unwrap_err().contains("20 MB"));
        assert_eq!(fs::read_dir(root.join("figures")).unwrap().count(), before);
        // A dropped file from outside is copied; a second drop of the same name does not overwrite.
        fs::write(out.join("Plot 1.jpeg"), "x").unwrap();
        fs::write(out.join("notes.txt"), "x").unwrap();
        assert_eq!(w.import_image(out.join("Plot 1.jpeg").to_str().unwrap()).unwrap(), ("figures/plot-1.jpeg".into(), true));
        assert_eq!(w.import_image(out.join("Plot 1.jpeg").to_str().unwrap()).unwrap(), ("figures/plot-1-2.jpeg".into(), true));
        assert!(w.import_image(out.join("notes.txt").to_str().unwrap()).unwrap_err().contains("not a picture"));
        assert!(w.import_image(out.join("missing.png").to_str().unwrap()).unwrap_err().contains("not found"));
        // A picture already in the project is only referenced, even through a ..
        fs::create_dir_all(root.join("img")).unwrap();
        fs::write(root.join("img/a.png"), "x").unwrap();
        let inside = format!("{}/img/../img/a.png", root.display());
        assert_eq!(w.import_image(&inside).unwrap(), ("img/a.png".into(), false));
        assert!(!root.join("figures/a.png").exists());
        // A figures folder that is a link out of the project is never written through.
        #[cfg(unix)]
        {
            fs::remove_dir_all(root.join("figures")).unwrap();
            std::os::unix::fs::symlink(&out, root.join("figures")).unwrap();
            assert!(w.paste_image("x.png", "image/png", &png).is_err());
            assert!(!out.join("x.png").exists());
        }
        // The reply names the picture as the open document writes it.
        let w = Workspace { root: Some(root.clone()), known: map(&[("latex/main.tex", "\\documentclass{article}".to_string()), ("latex/ch/one.tex", "% !TEX root = ../main.tex\nHi".to_string()), ("chap/a.typ", String::new())]), ..Default::default() };
        let r = |w: &Workspace, open: &str, added: Result<(String, bool), String>| w.image_reply(&json!(7), open, added);
        let ok = |p: &str| Ok((p.to_string(), true));
        assert_eq!(r(&w, "main.typ", ok("figures/a.png"))["rel"], "figures/a.png");
        assert_eq!(r(&w, "chap/a.typ", ok("figures/a.png"))["rel"], "../figures/a.png");
        assert_eq!(r(&w, "latex/ch/one.tex", ok("latex/figures/a.png"))["rel"], "figures/a.png"); // from main.tex, not one.tex
        assert_eq!(r(&w, "latex/main.tex", ok("figures/a.png"))["rel"], "../figures/a.png");
        assert_eq!(r(&w, "main.typ", Err("nope".into()))["error"], "nope");
        // The Figure button: a choice outside the project is copied, inside it is referenced,
        // Cancel writes nothing and is not an error.
        #[cfg(unix)]
        fs::remove_file(root.join("figures")).unwrap(); // the link from above
        fs::write(out.join("pick.png"), "x").unwrap();
        let mut pw = Workspace { root: Some(root.clone()), ..Default::default() };
        let picked = pw.picked_image(&json!(3), "chap/a.typ", Some(out.join("pick.png").to_str().unwrap().to_string()));
        assert_eq!((picked["path"].as_str(), picked["rel"].as_str(), picked["copied"].as_bool()), (Some("figures/pick.png"), Some("../figures/pick.png"), Some(true)));
        assert!(root.join("figures/pick.png").exists());
        let picked = pw.picked_image(&json!(4), "main.typ", Some(inside.clone()));
        assert_eq!((picked["path"].as_str(), picked["copied"].as_bool()), (Some("img/a.png"), Some(false)));
        let before = fs::read_dir(root.join("figures")).unwrap().count();
        let cancelled = pw.picked_image(&json!(5), "main.typ", None);
        assert_eq!(cancelled, json!({"type": "image_added", "req": 5, "cancelled": true}));
        assert_eq!(fs::read_dir(root.join("figures")).unwrap().count(), before);
        assert!(pw.picked_image(&json!(6), "main.typ", Some("/tmp/notes.txt".into()))["error"].is_string());
        if let Ok(dump) = std::env::var("QUIRE_DUMP") {
            let replies = json!({
                "typst": r(&w, "main.typ", ok("figures/results.png")),
                "typst_sub": r(&w, "chap/a.typ", ok("figures/results.png")),
                "latex_chapter": r(&w, "latex/ch/one.tex", ok("latex/figures/results.png")),
                "markdown": r(&w, "markdown/notes.md", ok("figures/my-plot.png")),
                "quarto": r(&w, "quarto/report.qmd", ok("figures/my-plot.png")),
                "pick_cancelled": pw.picked_image(&json!(7), "main.typ", None),
                "pick_outside": pw.picked_image(&json!(7), "main.typ", Some(out.join("pick.png").to_str().unwrap().to_string())),
                "inside": r(&w, "main.typ", Ok(("img/a.png".into(), false))),
                "unsupported": r(&w, "main.typ", Workspace { root: Some(root.clone()), ..Default::default() }.import_image("/tmp/notes.txt")),
                "oversized": r(&w, "main.typ", Err(Workspace::default().paste_image("big.png", "image/png", &big).unwrap_err())),
            });
            fs::write(format!("{dump}/image-replies.json"), replies.to_string()).unwrap();
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_keeps_what_the_writer_did_not_change() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("quire-bytes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.md");
        let mut w = Workspace { root: Some(dir.clone()), ..Default::default() };
        // The byte order mark and every line ending stay as they were.
        for (was, from, to, then) in [
            ("\u{feff}one\r\ntwo\r\n", "two", "2", "\u{feff}one\r\n2\r\n"),
            ("one\r\ntwo\r\n", "one", "one\nand", "one\r\nand\r\ntwo\r\n"),
            ("a\r\nb\nc\r\nd\n", "c", "C", "a\r\nb\nC\r\nd\n"),
            ("a\r\nb\nc\r\nd", "a\nb\nc\n", "", "d"),
            ("a\rb\r", "b", "b", "a\rb\r"),
            ("a\nb\n", "b", "", "a\n\n"),
        ] {
            fs::write(&p, was).unwrap();
            w.known.insert("a.md".into(), w.read("a.md").unwrap());
            let new = w.known["a.md"].replacen(from, to, 1);
            assert_eq!(w.save("a.md", &new, None), Ok(true));
            assert_eq!(fs::read_to_string(&p).unwrap(), then, "{was:?}");
        }
        // Another program wrote something Quire cannot read: it is not written over.
        fs::write(&p, b"caf\xe9").unwrap();
        assert!(w.save("a.md", "mine", None).unwrap_err().contains("UTF-8"));
        assert_eq!(fs::read(&p).unwrap(), b"caf\xe9");
        // A document over the size limit is still compared with the disk before a save.
        let long = "x".repeat(MAX_DOCUMENT as usize + 1);
        fs::write(&p, &long).unwrap();
        w.known.insert("a.md".into(), long.clone());
        fs::write(&p, format!("{long} theirs")).unwrap();
        assert_eq!(w.save("a.md", "mine", None), Ok(false));
        // A write that a crash cut short is finished when the folder opens.
        fs::write(&p, "The first").unwrap();
        fs::write(dir.join(".a.md.quire-saving"), "The first half and the second.").unwrap();
        finish_write(&p);
        assert_eq!(fs::read_to_string(&p).unwrap(), "The first half and the second.");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_comes_back_is_not_all_new() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("quire-back-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut w = Workspace { root: Some(dir.clone()), ..Default::default() };
        w.known.insert("a.md".into(), "mine".into());
        w.gone("a.md");
        w.external("a.md", "mine".into());
        assert_eq!((w.known.get("a.md").map(String::as_str), w.baseline.len()), (Some("mine"), 0));
        w.gone("a.md");
        w.external("a.md", "mine, changed".into());
        assert_eq!(w.baseline["a.md"], "mine");
        w.gone("a.md");
        w.external("a.md", "mine, changed".into());
        assert_eq!(w.baseline["a.md"], "mine", "what waited for review still does");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_rules() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("quire-rules-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut w = Workspace { root: Some(dir.clone()), ..Default::default() };
        assert_eq!(w.rules(), "");
        w.add_rule("Do not change my semicolons.").unwrap();
        w.add_rule("Do not change my semicolons.").unwrap();
        w.add_rule("Do not change my dashes.\nAnd more").unwrap();
        assert!(w.rules().contains("every change:\n- Do not change my semicolons.\n- Do not change my dashes.\n"));
        assert!(w.baseline.is_empty(), "the writer's own rule is not a change to review");
        // The writer's own edits count, and stay.
        fs::write(dir.join(RULES), "Mine\n* Keep British spelling.").unwrap();
        w.add_rule("Do not change my commas.").unwrap();
        assert_eq!(fs::read_to_string(dir.join(RULES)).unwrap(), "Mine\n* Keep British spelling.\n- Do not change my commas.\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_never_cuts_short() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("quire-save-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut w = Workspace { root: Some(dir.clone()), ..Default::default() };
        // A file whose folder went away is put back, folder and all.
        assert_eq!(w.save("notes/a.md", "one", None), Ok(true));
        assert_eq!(fs::read_to_string(dir.join("notes/a.md")).unwrap(), "one");
        assert_eq!(fs::read_dir(dir.join("notes")).unwrap().count(), 1); // no copy left behind
        // Someone else wrote it first: their text stays, and the page hears that ours was not written.
        fs::write(dir.join("notes/a.md"), "theirs").unwrap();
        assert_eq!(w.save("notes/a.md", "ours", None), Ok(false));
        assert_eq!(fs::read_to_string(dir.join("notes/a.md")).unwrap(), "theirs");
        assert_eq!(w.save("notes/a.md", "ours", None), Ok(true));
        // The copy cannot be written (a folder is in its place, as when the disk is full): the file is whole.
        fs::create_dir(dir.join("notes/.a.md.quire-saving")).unwrap();
        assert!(w.save("notes/a.md", "longer than before", None).is_err());
        assert_eq!(fs::read_to_string(dir.join("notes/a.md")).unwrap(), "ours");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn new_project() {
        let dir = std::env::temp_dir().join(format!("quire-new-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for k in TEMPLATES {
            let sub = dir.join(k.0); // Markdown and Smart both start with main.md
            fs::create_dir_all(&sub).unwrap();
            write_template(sub.to_str().unwrap(), k).unwrap();
            assert_eq!(fs::read_to_string(sub.join(k.2)).unwrap(), k.3);
            // Only a Smart document has a side file.
            assert_eq!(side_path(&sub, k.2).exists(), k.0 == "smart", "{}", k.0);
        }
        let d = dir.join("typst");
        // The writer's own file is kept, not replaced by the template.
        fs::write(d.join("main.typ"), "mine").unwrap();
        assert!(write_template(d.to_str().unwrap(), TEMPLATES[0]).is_err());
        assert_eq!(fs::read_to_string(d.join("main.typ")).unwrap(), "mine");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn smart_side_file() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!("quire-smart-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("notes")).unwrap();
        fs::write(root.join("a.md"), "text").unwrap();
        fs::write(root.join("notes/b.md"), "text").unwrap();
        let w = Workspace { root: Some(root.clone()), ..Default::default() };
        let data = json!({"brief": "Quiz me", "voice": "editor", "comments": []});
        assert_eq!(w.read_side("a.md"), None); // a plain Markdown file
        w.save_side("a.md", &data).unwrap();
        w.save_side("notes/b.md", &data).unwrap();
        assert_eq!(w.read_side("a.md"), Some(data.clone()));
        assert!(w.save_side("../outside.md", &data).is_err());
        fs::write(side_path(&root, "a.md"), "{broken").unwrap();
        assert_eq!(w.read_side("a.md"), None);
        w.save_side("a.md", &data).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_text() {
        let p = std::env::temp_dir().join(format!("quire-bom-{}.typ", std::process::id()));
        fs::write(&p, "\u{feff}= Title\r\nText \u{feff}kept\r").unwrap();
        assert_eq!(super::read_text(&p).unwrap(), "= Title\nText \u{feff}kept\n");
        let _ = fs::remove_file(&p);
    }

    #[tokio::test]
    async fn convert_into_a_new_folder() {
        // A document never built before: its build folder does not exist yet.
        let dir = std::env::temp_dir().join(format!("quire-convert-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("main.typ"), "= Hello").unwrap();
        let out = dir.join("never-made");
        convert(&dir.join("main.typ"), &dir, "html", None, &out).await.unwrap();
        assert!(fs::read_to_string(out.join("main.html")).unwrap().contains("Hello"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn workspace() {
        let dir = std::env::temp_dir().join(format!("quire-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let text = |rel: &str| fs::read_to_string(root.join(rel)).unwrap();
        fs::write(root.join("main.typ"), "old").unwrap();
        *ws() = Workspace { root: Some(root.clone()), known: map(&[("main.typ", "old".to_string())]), ..Default::default() };
        {
            let mut w = ws();
            // The agent edits a file during turn 1 and creates another.
            w.turn = 1;
            fs::write(root.join("main.typ"), "agent").unwrap();
            w.external("main.typ", "agent".into());
            w.external("new.typ", "created".into());
            assert_eq!(w.baseline, map(&[("main.typ", "old".to_string()), ("new.typ", String::new())]));
            let before = map(&[("main.typ", Some("old".to_string())), ("new.typ", None)]);
            assert_eq!(w.checkpoints, BTreeMap::from([(1, before)]));

            // A save from a stale editor must not overwrite a newer disk version, and says it wrote nothing.
            fs::write(root.join("main.typ"), "agent again").unwrap();
            assert_eq!(w.save("main.typ", "stale editor text", Some("old".into())), Ok(false));
            assert_eq!(text("main.typ"), "agent again");

            // Quitting does not accept them: they wait again when the folder opens.
            w.history = Some(dir.with_extension("kept"));
            w.keep_waiting();
            let mut later = Workspace { root: w.root.clone(), known: w.known.clone(), history: w.history.clone(), ..Default::default() };
            assert_eq!(later.waiting().unwrap(), w.baseline);
            later.known.insert("main.typ".into(), "old".into()); // put back by hand meanwhile
            assert_eq!(later.waiting().unwrap(), map(&[("new.typ", String::new())]));
            later.keep_waiting(); // nothing waits now
            assert!(later.waiting().is_none());
            w.history = None;

            // Accepting everything clears the baseline.
            assert_eq!(w.save("main.typ", "agent again", None), Ok(true));
            assert!(!w.baseline.contains_key("main.typ"));

            // A read-only file: the save fails in plain words and the disk keeps its text.
            let locked = root.join("locked.typ");
            fs::write(&locked, "kept").unwrap();
            w.known.insert("locked.typ".into(), "kept".into());
            let mut perms = fs::metadata(&locked).unwrap().permissions();
            perms.set_readonly(true);
            fs::set_permissions(&locked, perms.clone()).unwrap();
            let e = w.save("locked.typ", "new words", None).unwrap_err();
            assert!(e.contains("read-only") && !e.contains("os error"), "{e}");
            assert_eq!(text("locked.typ"), "kept");
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            fs::set_permissions(&locked, perms).unwrap();
            fs::remove_file(&locked).unwrap();
            w.known.remove("locked.typ");

            // Restore puts files back to before turn 1 and removes created ones.
            fs::write(root.join("new.typ"), "created").unwrap();
            w.restore(1).unwrap();
            assert_eq!(text("main.typ"), "old");
            assert!(!root.join("new.typ").exists());
            assert!(w.checkpoints.is_empty());

            // A file the agent moves away comes back with Restore.
            fs::write(root.join("ch.typ"), "one").unwrap();
            w.known.insert("ch.typ".into(), "one".into());
            w.turn = 2;
            fs::rename(root.join("ch.typ"), root.join("moved.typ")).unwrap();
            w.gone("ch.typ");
            w.external("moved.typ", "one".into());
            w.restore(2).unwrap();
            assert_eq!(text("ch.typ"), "one");
            assert!(!root.join("moved.typ").exists() && !w.known.contains_key("moved.typ"));

            // Restoring a later turn keeps the earlier turn's changes waiting for review.
            w.turn = 3;
            w.external("ch.typ", "two".into());
            w.turn = 4;
            w.external("ch.typ", "three".into());
            w.restore(4).unwrap();
            assert_eq!(text("ch.typ"), "two");
            assert_eq!(w.baseline.get("ch.typ").map(String::as_str), Some("one"));
            w.baseline.clear();

            // Files and folders: create, rename (tracked changes follow), delete (to the Trash).
            w.create("notes/ch1.typ", false).unwrap();
            assert_eq!(text("notes/ch1.typ"), "");
            w.create("figures", true).unwrap();
            assert!(root.join("figures").is_dir());
            w.baseline.insert("notes/ch1.typ".into(), "old text".into());
            w.create("solo.md", false).unwrap();
            let side = json!({"brief": "b", "voice": "inkling", "comments": []});
            w.save_side("notes/ch1.typ", &side).unwrap();
            w.save_side("solo.md", &side).unwrap();
            w.rename("notes", "chapters", &Value::Null).unwrap();
            assert!(root.join("chapters/ch1.typ").exists() && !root.join("notes").exists());
            // A Smart document's side file follows it, alone or in a folder.
            assert_eq!(w.read_side("chapters/ch1.typ"), Some(side.clone()));
            assert!(!side_path(&root, "notes/ch1.typ").exists());
            w.rename("solo.md", "duo.md", &Value::Null).unwrap();
            assert_eq!((w.read_side("duo.md"), w.read_side("solo.md")), (Some(side.clone()), None));
            w.delete("duo.md").unwrap();
            assert_eq!(w.baseline, map(&[("chapters/ch1.typ", "old text".to_string())]));
            assert!(w.create("chapters/ch1.typ", false).is_err());
            assert!(w.rename("chapters", "chapters/in", &Value::Null).is_err());
            assert!(w.delete("").is_err());
            w.delete("chapters").unwrap();
            let smart = root.join(".quire/smart");
            assert_eq!(*lock(&TRASHED), [root.join("duo.md"), smart.join("duo.md.json"), root.join("chapters"), smart.join("chapters")]);
            assert!(!w.baseline.contains_key("chapters/ch1.typ"));

            // Paths outside the folder are refused.
            assert!(w.path("../outside.typ").is_err());
        }

        // A page still showing another folder cannot save into this one.
        let save = json!({"type": "save", "root": "/some/other/folder", "path": "main.typ", "content": "x"});
        assert!(handle(&save).await.is_err());
        assert_eq!(text("main.typ"), "old");

        // Each save, and each request that replaces the page's text, hears back by its `req`;
        // a failure is in the writer's words, without the request's name.
        let here = page(&root);
        let answers = |req: u64| lock(&SENT).iter().filter(|m| m["req"] == req).cloned().collect::<Vec<_>>();
        safe(json!({"type": "save", "root": here, "req": 101, "path": "main.typ", "content": "saved"})).await;
        assert_eq!(answers(101), [json!({"type": "saved", "path": "main.typ", "req": 101, "ok": true})]);
        assert_eq!(text("main.typ"), "saved");
        safe(json!({"type": "open_file", "root": here, "req": 102, "path": "main.typ"})).await;
        assert_eq!(answers(102), [json!({"type": "done", "req": 102})]);
        safe(json!({"type": "open_file", "root": here, "req": 103, "path": "gone.typ"})).await;
        assert_eq!(answers(103), [json!({"type": "error", "message": "gone.typ cannot be opened. It was not found: it may have been moved or deleted.", "req": 103, "op": "open_file", "kind": null})]);

        // Labels: definitions, uses, and look-alikes in comments, raw text, math and e-mails.
        let found = labels(&map(&[
            ("main.typ", "= Intro <intro>\nSee @fig:a. and #link(<intro>)[here].\n// <old> @gone\n$a<b>c$ `<raw>`\n#show <note>: none".to_string()),
            ("ch/a.typ", "#figure[x] <fig:a>\nmail me@site.org <unused>".to_string()),
            ("refs.bib", "<nope>".to_string()),
        ]));
        let found: Vec<_> = found.iter().map(|f| (f["name"].as_str().unwrap(), f["path"].as_str().unwrap(), f["line"].as_u64().unwrap(), f["refs"].as_u64().unwrap())).collect();
        assert_eq!(found, [("fig:a", "ch/a.typ", 0, 1), ("unused", "ch/a.typ", 1, 0), ("intro", "main.typ", 0, 1)]);
        // \$ is a dollar sign and :// a URL, not math or a comment.
        assert_eq!(blank_hidden(r"a \$ <x> $m$ https://y.z <w> // c", Lang::Typst), r"a \$ <x>     https://y.z <w>     ");

        // LaTeX: \label and the \ref family, but not in comments (\% is no comment) or verbatim.
        // Quarto: {#...} attributes and chunk labels, but not in comments.
        let found = labels(&map(&[
            ("paper.tex", "\\section{A}\\label{sec:a} 5\\% \\label{pct}\nSee \\ref{sec:a}, \\cref{sec:a,fig:b}. % \\label{old}\n\\begin{verbatim}\n\\label{no}\n\\end{verbatim}".to_string()),
            ("report.qmd", "## A {#sec-q}\nSee @sec-q.\n```{r}\n#| label: fig-b\nplot(1)\n```\n<!-- {#sec-old} -->".to_string()),
            ("notes.md", "# A {#sec-md}".to_string()),
        ]));
        let found: Vec<_> = found.iter().map(|f| (f["name"].as_str().unwrap(), f["line"].as_u64().unwrap(), f["refs"].as_u64().unwrap())).collect();
        assert_eq!(found, [("sec:a", 0, 2), ("pct", 0, 0), ("sec-q", 0, 1), ("fig-b", 3, 0)]);
        assert_eq!(language_name("a/b.qmd"), "Quarto");
        assert_eq!(quarto_pdf("---\ntitle: A pdf guide\nformat: html\n---\nformat: pdf"), "typst");
        assert_eq!(quarto_pdf("---\nformat: pdf\n---"), "pdf");
        assert_eq!(quarto_pdf("---\nformat:\n  pdf:\n    toc: true\n---"), "pdf");

        // Citations: DOI and arXiv forms, and keys made from the first author and year.
        assert_eq!(doi_of(" https://doi.org/10.1038/nature14539 ").unwrap(), "10.1038/nature14539");
        assert_eq!(doi_of("arXiv:1706.03762v5").unwrap(), "10.48550/arXiv.1706.03762");
        assert_eq!(doi_of("https://arxiv.org/abs/1706.03762").unwrap(), "10.48550/arXiv.1706.03762");
        assert_eq!(doi_of("hep-th/9901001").unwrap(), "10.48550/arXiv.hep-th/9901001");
        assert!(doi_of("attention is all you need").is_err());
        let entry = "@misc{https://doi.org/x, author = {Vaswani, Ashish and Shazeer, Noam}, year = {2017}}";
        assert_eq!(cite_key(entry, &HashSet::new()), "vaswani2017");
        assert_eq!(cite_key(entry, &HashSet::from(["vaswani2017".to_string()])), "vaswani2017a");
        assert_eq!(cite_key(r#"@article{k, author={M{\"u}ller, J.}, year={2020}}"#, &HashSet::new()), "muller2020");
        assert_eq!(cite_key("@article{k, author={Müller, J.}, year={2020}}", &HashSet::new()), "muller2020");
        assert_eq!(cite_key("@misc{k, title={No author}}", &HashSet::new()), "ref");

        // A citation already in the .bib file is not fetched again.
        fs::write(root.join("refs.bib"), "@article{lecun2015, title={Deep learning}, doi={10.1038/Nature14539}}\n").unwrap();
        ws().known = map(&[("main.typ", r#"#bibliography("refs.bib")"#.to_string())]);
        let r = cite("10.1038/nature14539", "main.typ", Some("deep")).await.unwrap();
        assert_eq!(r, json!({"key": "lecun2015", "bib": "refs.bib", "linked": true, "added": false, "wanted": "deep"}));

        // Each language finds its .bib file its own way, and the LaTeX main file.
        {
            let mut w = ws();
            w.known = map(&[
                ("ch/one.tex", "% !TEX root = ../paper.tex\n\\section{One}".to_string()),
                ("ch/two.tex", "\\section{Two}".to_string()),
                ("paper.tex", "\\documentclass{article}\n\\bibliography{lit/refs}".to_string()),
                ("_quarto.yml", "project:\n  type: default\nbibliography:\n  - refs/quarto.bib".to_string()),
            ]);
            assert_eq!(w.bib_file("ch/one.tex").unwrap(), ("lit/refs.bib".to_string(), true));
            assert_eq!(w.bib_file("report.qmd").unwrap(), ("refs/quarto.bib".to_string(), true));
            assert_eq!(w.bib_file("main.typ").unwrap(), ("refs.bib".to_string(), false));
            assert_eq!(w.latex_main("ch/one.tex"), "paper.tex");
            assert_eq!(w.latex_main("ch/two.tex"), "paper.tex");
            assert_eq!(w.latex_main("paper.tex"), "paper.tex");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn citation_entry_goes_under_the_writers_key() {
        let entry = "@article{https://doi.org/10.1/x, author = {Knuth, Donald}, year = {1984}}\n";
        // Empty bib: the wanted key is used, the made-up one is not.
        let (key, text) = add_entry("", entry, Some("knuth1984")).unwrap();
        assert_eq!((key.as_str(), text.starts_with("@article{knuth1984,")), ("knuth1984", true));
        assert!(!text.contains("doi.org/10.1/x,"));
        // No wanted key: made from author and year, as before; existing entries are kept.
        let bib = "@book{a, title={A}}\n";
        let (key, text) = add_entry(bib, entry, None).unwrap();
        assert_eq!(key, "knuth1984");
        assert!(text.starts_with("@book{a, title={A}}\n\n@article{knuth1984,"));
        // The paper is already there under another key: reported, not added twice.
        let bib = "@article{knuth1984a, title={T}, doi={10.1/X}}\n";
        assert_eq!(doi_key(bib, "10.1/x").as_deref(), Some("knuth1984a"));
        assert_eq!(doi_key(bib, "10.2/y"), None);
        // The key belongs to a different paper: refused, bib untouched.
        let err = add_entry("@book{knuth1984, title={Other}}", entry, Some("knuth1984")).unwrap_err();
        assert!(err.contains("already used for a different paper"), "{err}");
        // Keys BibTeX cannot read are refused; common punctuation is fine.
        for bad in ["a b", "a,b", "a{b", "", "a=b", "é"] {
            assert!(add_entry("", entry, Some(bad)).unwrap_err().contains("cannot be a citation key"), "{bad}");
        }
        assert!(add_entry("", entry, Some("fig:a-b_c.1+2")).is_ok());
        // BibTeX compares keys without case.
        assert!(add_entry("@book{Knuth1984, title={Other}}", entry, Some("knuth1984")).is_err());
        // doi.org sent something that is not BibTeX.
        assert!(add_entry("", "<html>", Some("k")).is_err());
    }

    #[test]
    fn latex_diagnostics_find_project_files_and_lines() {
        let root = resolve(&std::env::temp_dir().join("quire-latex-diagnostic-root"));
        let main = root.join("latex/main.tex");
        let errors = latex_diagnostics("error: main.tex:7: Undefined control sequence\nmain.tex:7: Undefined control sequence", &main, &root);
        assert_eq!(errors.len(), 1, "duplicate log lines collapse");
        assert_eq!(errors[0]["path"], "latex/main.tex");
        assert_eq!(errors[0]["line"], 6);
        assert!(errors[0]["message"].as_str().unwrap().contains("Unknown LaTeX command"));
        let errors = latex_diagnostics("./chapters/intro.tex:12: Missing $ inserted.", &main, &root);
        assert_eq!(errors[0]["path"], "latex/chapters/intro.tex");
        assert_eq!(errors[0]["line"], 11);
        assert!(latex_diagnostics("../../outside.tex:3: Error", &main, &root).is_empty(), "never jump outside the project");
        assert!(latex_diagnostics("main.tex:0: Error", &main, &root).is_empty());
    }

    #[test]
    fn latex_diagnostics_name_the_command_or_file_from_real_logs() {
        let root = resolve(&std::env::temp_dir().join("quire-latex-cause-root"));
        let main = root.join("main.tex");
        // tectonic: the summary line first, the raw log after it
        let d = latex_diagnostics(include_str!("../../web/fixtures/tectonic-a.log"), &main, &root);
        assert_eq!(d[0]["command"], "\\includegraphics");
        assert_eq!(d[0]["message"], "Unknown command \\includegraphics.");
        let d = latex_diagnostics(include_str!("../../web/fixtures/tectonic-e.log"), &main, &root);
        assert_eq!(d[0]["file"], "missing.tex");
        assert!(d[0].get("command").is_none());
        // latexmk -file-line-error: each error is followed by its own l.N line
        let log = "./chapter.tex:3: Undefined control sequence.\nl.3 \\foo\n\n./main.tex:3: Undefined control sequence.\nl.3 Hello \\textbff\n {x}";
        let d = latex_diagnostics(log, &main, &root);
        assert_eq!((d[0]["path"].as_str(), d[0]["command"].as_str()), (Some("chapter.tex"), Some("\\foo")));
        assert_eq!((d[1]["path"].as_str(), d[1]["command"].as_str()), (Some("main.tex"), Some("\\textbff")));
        // a context line with another number belongs to no one
        let d = latex_diagnostics("main.tex:3: Undefined control sequence.\nl.9 \\foo", &main, &root);
        assert!(d[0].get("command").is_none());
        if let Ok(out) = std::env::var("QUIRE_DUMP") {
            // What the page hears for the 0035 driver: real parsed logs and a real Typst diagnostic.
            let fixture = |log: &str| latex_diagnostics(log, &main, &root);
            let multi = "./ch/intro.tex:2: Undefined control sequence.\nl.2 \\SI\n{5}{m}\n\n./main.tex:3: LaTeX Error: File `figs/pik.png' not found.\nl.3 \\includegraphics{figs/pik.png}";
            let dir = std::env::temp_dir().join(format!("quire-0035-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("main.typ"), "#image(\"figs/pik.png\")\n").unwrap();
            let typst = crate::engine::diagnostics(&dir.join("main.typ"), &dir, &BTreeMap::new()).unwrap();
            let dump = json!({
                "tex_a": fixture(include_str!("../../web/fixtures/tectonic-a.log")), "tex_d": fixture(include_str!("../../web/fixtures/tectonic-d.log")),
                "tex_e": fixture(include_str!("../../web/fixtures/tectonic-e.log")), "tex_multi": fixture(multi), "typst_pic": typst,
            });
            fs::write(format!("{out}/error-fix-diagnostics.json"), dump.to_string()).unwrap();
            let _ = fs::remove_dir_all(&dir);
        }
    }

}

#[cfg(all(test, windows))]
mod vt_tests {
    use super::*;

    fn strip(said: &str) -> String {
        let mut out = String::new();
        VtStrip::default().feed(said.as_bytes(), &mut out);
        out
    }

    #[test]
    fn keeps_text_drops_codes() {
        assert_eq!(strip("\x1b[2J\x1b[1;31mred\x1b[m plain\x07\x1b]0;title\x07!"), "red plain!");
        assert_eq!(strip("\x1b]8;;http://x\x1b\\link"), "link");
        assert_eq!(strip("a\r\nb\rc\rd"), "a\nbcd"); // lone \r redraws are dropped
        assert_eq!(strip("k\tv\n"), "k\tv\n");
    }

    #[test]
    fn codes_cut_by_a_read_still_go() {
        let mut v = VtStrip::default();
        let mut out = String::new();
        v.feed(b"\x1b", &mut out);
        v.feed(b"[31mred", &mut out);
        v.feed(b"\x1b]0;ti", &mut out);
        v.feed(b"tle\x07!", &mut out);
        assert_eq!(out, "red!");
    }

    #[test]
    fn characters_cut_by_a_read_still_come() {
        let mut v = VtStrip::default();
        let mut out = String::new();
        for b in "héllo wörld ✓".bytes() {
            v.feed(&[b], &mut out);
        }
        assert_eq!(out, "héllo wörld ✓");
    }
}

#[cfg(all(test, windows))]
mod pty_tests {
    // The whole road in miniature: a prompt on a pseudo-terminal, an answer written in,
    // the answer echoed back — what the embedded setup does, proved without the app.
    #[test]
    fn pty_runs_a_prompt() {
        use portable_pty::{native_pty_system, CommandBuilder, PtySize};
        use std::io::{Read, Write};
        let pair = native_pty_system()
            .openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
            .unwrap();
        let mut cmd = CommandBuilder::new("cmd");
        cmd.args(["/v:on", "/c"]);
        cmd.arg("set /p X=key: & echo got[!X!]");
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        let mut killer = child.clone_killer();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut writer = pair.master.take_writer().unwrap();
        let _console = pair.master; // a closed console takes its child down with it
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(15));
            let _ = killer.kill();
        });
        writer.write_all(b"hello\r").unwrap();
        writer.flush().unwrap();
        let mut raw = String::new();
        let _ = reader.read_to_string(&mut raw); // the end comes when the child does
        let _ = child.wait().unwrap();
        let mut strip = super::VtStrip::default();
        let mut text = String::new();
        strip.feed(raw.as_bytes(), &mut text);
        assert!(text.contains("got[hello]"), "prompt/answer missing, got {text:?}");
    }
}
