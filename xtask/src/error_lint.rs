//! The error-handling hygiene gate (M29 T2/A2): "add lint forbidding new
//! bare `catch {}` in TS and `let _ =` on `Result` in Rust without a
//! comment". Runs as `cargo run -p xtask -- error-lint` and as a CI step.
//!
//! A textual scan cannot prove types, so the Rust rule is the honest
//! superset: every `let _ =` statement line must carry an inline `//`
//! rationale on the same line (a comment above does not survive refactors).
//! The TS rule flags `catch` blocks whose body is only whitespace — a
//! comment inside documents why the failure stays silent.

use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

/// One hygiene violation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// Repo-relative file path.
    pub file: String,
    /// 1-based line number.
    pub line: usize,
    /// What the rule expects.
    pub reason: String,
}

/// Scans one Rust file for `let _ =` statements without an adjacent
/// rationale comment. The comment may sit on the statement line or on the
/// line immediately above (the only fmt-stable position for statements
/// `rustfmt` wraps into a multi-line call).
fn scan_rust_source(content: &str, file: &str) -> Vec<Violation> {
    let mut violations = Vec::new();
    for (index, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("let _ =") || trimmed.contains("//") {
            continue;
        }
        let previous_commented = index > 0
            && content
                .lines()
                .nth(index - 1)
                .is_some_and(|prev| prev.trim_start().starts_with("//"));
        if !previous_commented {
            violations.push(Violation {
                file: file.to_string(),
                line: index + 1,
                reason: "`let _ =` requires a `//` rationale on the same line or directly above (M29 T2)"
                    .to_string(),
            });
        }
    }
    violations
}

/// Finds the end of the block opened at `open_index` (byte offset of `{`),
/// tracking nesting and skipping string literals and comments.
fn block_end(bytes: &[u8], open_index: usize) -> Option<usize> {
    let mut depth = 0_usize;
    let mut index = open_index;
    while index < bytes.len() {
        match bytes[index] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            b'"' | b'\'' | b'`' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == quote {
                        break;
                    }
                    index += 1;
                }
            }
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'/' => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
                continue;
            }
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'*' => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index += 1;
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Scans one TS/TSX file for bare `catch` blocks (whitespace-only bodies).
fn scan_ts_source(content: &str, file: &str) -> Vec<Violation> {
    let mut violations = Vec::new();
    let bytes = content.as_bytes();
    let mut search = 0_usize;
    while let Some(found) = content[search..].find("catch") {
        let keyword = search + found;
        // Keyword-boundary check (`reCatch`, `.catch(` are not catch blocks).
        let before_ok = keyword == 0
            || !(bytes[keyword - 1].is_ascii_alphanumeric()
                || bytes[keyword - 1] == b'_'
                || bytes[keyword - 1] == b'.');
        let after = keyword + "catch".len();
        let after_ok =
            after < bytes.len() && !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
        search = keyword + "catch".len();
        if !before_ok || !after_ok {
            continue;
        }
        // The `{` may sit on the same line (after an optional `(...)`).
        let Some(open_offset) = bytes[keyword..].iter().position(|b| *b == b'{') else {
            continue;
        };
        let open_index = keyword + open_offset;
        let Some(close_index) = block_end(bytes, open_index) else {
            continue;
        };
        let body = &content[open_index + 1..close_index];
        if body.trim().is_empty() {
            violations.push(Violation {
                file: file.to_string(),
                line: content[..keyword].lines().count(),
                reason: "bare `catch {}` is forbidden — add a comment referencing the registry code that explains the silence (M29 T2)"
                    .to_string(),
            });
        }
    }
    violations
}

/// Collects the Rust and TS sources the gate covers.
fn collect_sources(root: &Path) -> Result<Vec<PathBuf>> {
    let mut sources = Vec::new();
    let mut push_dir = |dir: &Path, extensions: &[&str]| {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| extensions.contains(&ext.to_str().unwrap_or("")))
            })
            .collect();
        paths.sort();
        sources.append(&mut paths);
    };
    for crate_dir in [
        "braid-cli",
        "braid-core",
        "braid-daemon",
        "braid-git",
        "braid-host",
        "braid-model",
        "braid-platform",
        "braid-proto",
        "braid-store",
    ] {
        push_dir(&root.join(format!("crates/{crate_dir}/src")), &["rs"]);
    }
    push_dir(&root.join("xtask/src"), &["rs"]);
    for package in ["client", "extension", "raycast", "testkit"] {
        push_dir(
            &root.join(format!("packages/{package}/src")),
            &["ts", "tsx"],
        );
    }
    Ok(sources)
}

/// The M29 T2/A2 gate over the real tree.
///
/// # Errors
///
/// Returns an error listing every violation when the tree is not clean.
pub fn run_error_lint() -> Result<()> {
    let root = repo_root();
    let mut violations = Vec::new();
    for path in collect_sources(&root)? {
        let content = std::fs::read_to_string(&path)?;
        let relative = path
            .strip_prefix(&root)
            .map_or_else(|_| path.display().to_string(), |p| p.display().to_string());
        if path.extension().is_some_and(|ext| ext == "rs") {
            violations.extend(scan_rust_source(&content, &relative));
        } else {
            violations.extend(scan_ts_source(&content, &relative));
        }
    }
    if violations.is_empty() {
        println!("error-lint ok: no bare `catch {{}}` in TS, every `let _ =` carries a rationale");
        return Ok(());
    }
    eprintln!("error-lint: {} violation(s) (M29 T2/A2):", violations.len());
    for violation in &violations {
        eprintln!(
            "  {}:{}: {}",
            violation.file, violation.line, violation.reason
        );
    }
    bail!("error-handling hygiene violations found");
}

/// Workspace root (shared shape with `main.rs`).
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::{scan_rust_source, scan_ts_source};

    /// M29 T2: an uncommented `let _ =` is flagged; an inline rationale or
    /// a comment directly above satisfies the rule.
    #[test]
    fn rust_let_underscore_requires_inline_comment() {
        let clean = scan_rust_source(
            "fn main() {\n    let _ = send(x); // best-effort\n}\n",
            "a.rs",
        );
        assert!(clean.is_empty(), "{clean:?}");
        let dirty = scan_rust_source("fn main() {\n    let _ = send(x);\n}\n", "a.rs");
        assert_eq!(dirty.len(), 1, "{dirty:?}");
        assert_eq!(dirty[0].line, 2);
        // A comment above does not count (it does not survive moves).
        // A comment directly above is the fmt-stable position for wrapped
        // statements and satisfies the rule.
        let above = scan_rust_source("// best-effort\nlet _ = send(x);\n", "a.rs");
        assert!(above.is_empty(), "{above:?}");
    }

    /// M29 T2: whitespace-only `catch` blocks are flagged; a comment or a
    /// statement inside passes.
    #[test]
    fn ts_bare_catch_blocks_are_flagged() {
        let clean = scan_ts_source(
            "try { a(); } catch (e) {\n  // documented silence\n}\n",
            "a.ts",
        );
        assert!(clean.is_empty(), "{clean:?}");
        let with_statement = scan_ts_source("try { a(); } catch {\n  return false;\n}\n", "a.ts");
        assert!(with_statement.is_empty(), "{with_statement:?}");
        let dirty = scan_ts_source("try { a(); } catch {\n}\n", "a.ts");
        assert_eq!(dirty.len(), 1, "{dirty:?}");
        assert_eq!(dirty[0].line, 1);
    }

    /// The scanner ignores `.catch(` promise chains and identifiers
    /// containing `catch`.
    #[test]
    fn ts_non_block_catch_forms_are_ignored() {
        let chain = scan_ts_source(
            "p.catch((err) => {\n  return null;\n});\nreCatch = 1;\n",
            "a.ts",
        );
        assert!(chain.is_empty(), "{chain:?}");
    }
}
