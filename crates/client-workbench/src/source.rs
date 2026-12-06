//! Save into the repository: a const's literal in a `.rs` file, a key of a
//! TOML file. The workbench runs from a checkout (`CARGO_MANIFEST_DIR`), so
//! paths are under `crates/`; a write is one line per value and git is the
//! undo.

use std::fs;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Value};

/// The config a hosted room starts from, under `crates/`.
pub const LOCAL_CONFIG: &str = "server/config/local.toml";

/// `crates/` of the checkout the client was built from.
pub fn crates_dir() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
}

/// The client source file of a module, from a type path:
/// `citronad_client::render::trail::TrailParams` is `render/trail.rs`,
/// `citronad_client_render::trail::TrailParams` is `client-render/src/trail.rs`.
pub fn module_file(type_path: &str) -> String {
    let parts: Vec<&str> = type_path.split("::").collect();
    let krate = parts.first().copied().unwrap_or_default();
    let module = parts
        .get(1..parts.len().saturating_sub(1))
        .unwrap_or_default();
    let rel = if module.is_empty() {
        "lib.rs".to_owned()
    } else {
        format!("{}.rs", module.join("/"))
    };
    match krate.strip_prefix("citronad_client_") {
        Some(sub) => format!("client-{}/src/{rel}", sub.replace('_', "-")),
        None => rel,
    }
}

/// Whether `line` defines `const NAME:` (any visibility).
fn defines(line: &str, name: &str) -> bool {
    let line = line.trim_start();
    let line = match line.strip_prefix("pub") {
        Some(rest) if rest.starts_with('(') => rest.split_once(')').map_or("", |(_, r)| r),
        Some(rest) => rest,
        None => line,
    };
    line.trim_start()
        .strip_prefix("const ")
        .and_then(|rest| rest.trim_start().strip_prefix(name))
        .is_some_and(|rest| rest.trim_start().starts_with(':'))
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn client_src_dirs(crates: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(crates) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("client"))
        })
        .map(|path| path.join("src"))
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// The client file that defines `konst`: the only one, or `home` (relative to
/// `src/` or `crates/`) when several do. Scans `crates/client*/src/`.
pub fn locate(home: &str, konst: &str) -> Result<PathBuf, String> {
    let mut files = Vec::new();
    for src in client_src_dirs(&crates_dir()) {
        rust_files(&src, &mut files);
    }
    let found: Vec<PathBuf> = files
        .into_iter()
        .filter(|f| fs::read_to_string(f).is_ok_and(|t| t.lines().any(|l| defines(l, konst))))
        .collect();
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!(
            "{konst}: no const of that name in crates/client*/src"
        )),
        many => {
            let mod_home = home
                .strip_suffix(".rs")
                .map(|stem| format!("{stem}/mod.rs"));
            many.iter()
                .find(|f| f.ends_with(home) || mod_home.as_deref().is_some_and(|m| f.ends_with(m)))
                .cloned()
                .ok_or_else(|| format!("{konst}: defined in {} files", many.len()))
        }
    }
}

/// A plain literal: a number (with an optional type suffix) or a bool.
fn is_literal(text: &str) -> bool {
    let text = text.trim();
    text == "true"
        || text == "false"
        || (text.starts_with(|c: char| c.is_ascii_digit() || c == '-')
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+')))
}

/// `text` with the literal of `const NAME: T = literal;` replaced by `value`;
/// an error when the const is missing, defined twice, or not a plain literal.
pub fn rewrite_const(text: &str, name: &str, value: &str) -> Result<String, String> {
    let hits: Vec<usize> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| defines(l, name))
        .map(|(i, _)| i)
        .collect();
    let [at] = hits[..] else {
        return Err(format!("{name}: {} definitions", hits.len()));
    };
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    let line = &lines[at];
    let (head, tail) = line
        .split_once('=')
        .and_then(|(h, rest)| rest.split_once(';').map(|(lit, t)| (h, (lit, t))))
        .ok_or_else(|| format!("{name}: not on one line"))?;
    let (literal, after) = tail;
    if !is_literal(literal) {
        return Err(format!(
            "{name}: `{}` is not a plain literal",
            literal.trim()
        ));
    }
    lines[at] = format!("{head}= {value};{after}");
    Ok(lines.join("\n"))
}

/// Rewrite `(file, CONST, literal)` edits, one read and write per file. The
/// edits that cannot be made come back as notes.
pub fn write_consts(edits: &[(PathBuf, String, String)]) -> (usize, Vec<String>) {
    let mut done = 0;
    let mut notes = Vec::new();
    let mut files: Vec<&PathBuf> = edits.iter().map(|(f, ..)| f).collect();
    files.sort();
    files.dedup();
    for file in files {
        let shown = file.display();
        let Ok(mut text) = fs::read_to_string(file) else {
            notes.push(format!("cannot read {shown}"));
            continue;
        };
        let before = done;
        for (_, konst, value) in edits.iter().filter(|(f, ..)| f == file) {
            match rewrite_const(&text, konst, value) {
                Ok(next) => {
                    text = next;
                    done += 1;
                }
                Err(e) => notes.push(e),
            }
        }
        if done > before
            && let Err(e) = fs::write(file, text)
        {
            notes.push(format!("cannot write {shown}: {e}"));
            done = before;
        }
    }
    (done, notes)
}

/// Set (`Some`) or remove (`None`) `table.key` in `doc`, keeping the comments
/// around an existing value.
pub fn set_key(doc: &mut DocumentMut, table: &str, key: &str, value: Option<Value>) {
    let item = &mut doc[table];
    if item.is_none() {
        *item = toml_edit::table();
    }
    let Some(table) = item.as_table_like_mut() else {
        return;
    };
    match value {
        None => {
            table.remove(key);
        }
        Some(value) => match table.get_mut(key).and_then(Item::as_value_mut) {
            Some(old) => {
                let decor = old.decor().clone();
                *old = value;
                *old.decor_mut() = decor;
            }
            None => {
                table.insert(key, Item::Value(value));
            }
        },
    }
}

/// Apply `edit` to the TOML file at `path` (relative to `crates/`), keeping
/// the rest of the file as it is.
pub fn edit_toml(path: &str, edit: impl FnOnce(&mut DocumentMut)) -> Result<(), String> {
    let file = crates_dir().join(path);
    let shown = file.display();
    let text = fs::read_to_string(&file).map_err(|e| format!("cannot read {shown}: {e}"))?;
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e| format!("{shown} does not parse: {e}"))?;
    edit(&mut doc);
    fs::write(&file, doc.to_string()).map_err(|e| format!("cannot write {shown}: {e}"))
}

/// The one line a Save reports.
pub fn summary(done: usize, what: &str, notes: &[String]) -> String {
    let mut line = format!("Saved {done} value(s) to {what}");
    if !notes.is_empty() {
        line.push_str(&format!("; not saved: {}", notes.join("; ")));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "/// Doc.\n\
        pub(super) const VIEW_HEIGHT: f32 = 400.0;\n\
        const COUNT: u16 = 1_000; // why\n\
        pub const FLOOR: f32 = 1000.0 / 60.0;\n\
        const SPEED_MAX: f32 = 2.0;\n";

    #[test]
    fn a_const_literal_is_rewritten_in_place() {
        let text = rewrite_const(TEXT, "VIEW_HEIGHT", "512.5").unwrap();
        assert!(text.contains("pub(super) const VIEW_HEIGHT: f32 = 512.5;\n"));
        let text = rewrite_const(&text, "COUNT", "12").unwrap();
        assert!(text.contains("const COUNT: u16 = 12; // why\n"));
        assert_eq!(text.lines().count(), TEXT.lines().count());
    }

    #[test]
    fn a_name_prefix_an_expression_or_a_missing_const_is_refused() {
        // `SPEED` is a prefix of `SPEED_MAX`, not a definition of it.
        assert!(rewrite_const(TEXT, "SPEED", "1.0").is_err());
        assert!(
            rewrite_const(TEXT, "FLOOR", "1.0")
                .unwrap_err()
                .contains("not a plain literal")
        );
        assert!(rewrite_const(TEXT, "NOPE", "1.0").is_err());
    }

    #[test]
    fn a_module_file_comes_from_the_type_path() {
        assert_eq!(
            module_file("citronad_client::render::trail::TrailParams"),
            "render/trail.rs"
        );
        assert_eq!(
            module_file("citronad_client_render::trail::TrailParams"),
            "client-render/src/trail.rs"
        );
        assert_eq!(
            module_file("citronad_client_core::PlayThresholds"),
            "client-core/src/lib.rs"
        );
    }

    #[test]
    fn a_key_is_set_in_place_added_or_removed() {
        let mut doc: DocumentMut = "[round]\nsecs = 90 # long\n".parse().unwrap();
        set_key(&mut doc, "round", "secs", Some(60i64.into()));
        set_key(&mut doc, "round", "turn_interval_secs", Some(0.05.into()));
        set_key(&mut doc, "session", "tick_hz", Some(240.0.into()));
        assert_eq!(
            doc.to_string(),
            "[round]\nsecs = 60 # long\nturn_interval_secs = 0.05\n\n[session]\ntick_hz = 240.0\n"
        );
        set_key(&mut doc, "round", "turn_interval_secs", None);
        assert!(!doc.to_string().contains("turn_interval_secs"));
    }
}
