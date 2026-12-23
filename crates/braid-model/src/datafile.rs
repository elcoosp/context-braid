//! The registry data-file dialect (`docs/milestones/M29.md` T1, M53 T2):
//! a deliberately small YAML subset used by the repo's embedded data files
//! (`schema/error_codes.yaml`, agent signature tables) so schema-first data
//! stays dependency-free (decision D-07: "adapters are data") without adding
//! a YAML crate to the advisory surface (M4 T1).
//!
//! Dialect: comments (`#`), blank lines, mappings (`key: value` scalars and
//! bare `key:` followed by a deeper block), and sequences (`- item` scalars
//! or `- key: value` mappings). Everything is a string; callers interpret
//! scalars. No anchors, flow style, multi-line scalars or tabs.

/// One parsed node of the dialect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YamlNode {
    /// A bare or quoted scalar, unquoted and trimmed.
    Scalar(String),
    /// An ordered sequence of nodes.
    Sequence(Vec<YamlNode>),
    /// An ordered mapping; duplicate keys keep both entries (callers reject).
    Mapping(Vec<(String, YamlNode)>),
}

impl YamlNode {
    /// The scalar content, or `None` for containers.
    #[must_use]
    pub fn as_scalar(&self) -> Option<&str> {
        match self {
            Self::Scalar(value) => Some(value),
            _ => None,
        }
    }

    /// The sequence items, or `None` for other nodes.
    #[must_use]
    pub fn as_sequence(&self) -> Option<&[Self]> {
        match self {
            Self::Sequence(items) => Some(items),
            _ => None,
        }
    }

    /// The mapping entries, or `None` for other nodes.
    #[must_use]
    pub fn as_mapping(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Mapping(entries) => Some(entries),
            _ => None,
        }
    }

    /// The value under `key` in a mapping node.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Self> {
        self.as_mapping()?
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value)
    }
}

/// A parse failure with its 1-based source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatafileError {
    /// 1-based line the error was detected on.
    pub line: usize,
    /// What the parser expected versus found.
    pub message: String,
}

impl std::fmt::Display for DatafileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "data file line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for DatafileError {}

/// One raw, comment-stripped line: its 1-based source line and its content.
struct Line {
    number: usize,
    indent: usize,
    content: String,
}

/// Strips a full-line or trailing ` #` comment outside quotes and returns
/// `None` for blank/comment-only lines.
fn strip_comment(raw: &str) -> Option<String> {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = raw.as_bytes();
    let mut cut = raw.len();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double => {
                // A comment starts at `#` (start of line) or after whitespace.
                if index == 0 || raw.as_bytes()[index - 1].is_ascii_whitespace() {
                    cut = index;
                    break;
                }
            }
            _ => {}
        }
        index += 1;
    }
    let kept = raw[..cut].trim_end();
    if kept.trim().is_empty() {
        None
    } else {
        Some(kept.to_string())
    }
}

/// Counts the leading spaces of a content line; tabs are rejected by the
/// caller (dialect forbids tab indentation).
fn indent_of(content: &str) -> usize {
    content.len() - content.trim_start_matches(' ').len()
}

/// Unquotes a scalar that is fully wrapped in matching single or double
/// quotes; other scalars stay verbatim (trimmed).
fn unquote(value: &str) -> String {
    let trimmed = value.trim();
    for quote in ['\'', '"'] {
        if trimmed.len() >= 2 && trimmed.starts_with(quote) && trimmed.ends_with(quote) {
            return trimmed[1..trimmed.len() - 1].to_string();
        }
    }
    trimmed.to_string()
}

/// Parses the whole document: comment/blank stripping, tab rejection and the
/// top-level block parse.
///
/// # Errors
///
/// Returns [`DatafileError`] on tab indentation or malformed structure.
pub fn parse(input: &str) -> Result<YamlNode, DatafileError> {
    let mut lines = Vec::new();
    for (index, raw) in input.lines().enumerate() {
        if raw.contains('\t') {
            return Err(DatafileError {
                line: index + 1,
                message: "tab indentation is not allowed in the registry dialect".to_string(),
            });
        }
        if let Some(content) = strip_comment(raw) {
            lines.push(Line {
                number: index + 1,
                indent: indent_of(&content),
                content,
            });
        }
    }
    if lines.is_empty() {
        return Ok(YamlNode::Mapping(Vec::new()));
    }
    let mut cursor = 0_usize;
    let node = parse_block(&lines, &mut cursor, 0)?;
    if cursor < lines.len() {
        return Err(DatafileError {
            line: lines[cursor].number,
            message: "unexpected dedented content after the top-level block".to_string(),
        });
    }
    Ok(node)
}

/// Parses the block starting at `lines[cursor]` whose first line sits at
/// `min_indent`; advances the cursor past the block.
fn parse_block(
    lines: &[Line],
    cursor: &mut usize,
    min_indent: usize,
) -> Result<YamlNode, DatafileError> {
    let first = &lines[*cursor];
    if first.indent < min_indent {
        return Err(DatafileError {
            line: first.number,
            message: "block starts at an unexpected indent".to_string(),
        });
    }
    if first.content[first.indent..].starts_with("- ") {
        parse_sequence(lines, cursor, first.indent)
    } else {
        parse_mapping(lines, cursor, first.indent)
    }
}

/// Parses a sequence whose `- ` markers sit at `seq_indent`.
fn parse_sequence(
    lines: &[Line],
    cursor: &mut usize,
    seq_indent: usize,
) -> Result<YamlNode, DatafileError> {
    let mut items = Vec::new();
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent != seq_indent {
            break;
        }
        let marker = line.content.get(seq_indent..).unwrap_or("");
        let Some(item) = marker.strip_prefix("- ") else {
            if marker == "-" {
                *cursor += 1;
                if *cursor < lines.len() && lines[*cursor].indent > seq_indent {
                    items.push(parse_block(lines, cursor, seq_indent + 1)?);
                } else {
                    items.push(YamlNode::Scalar(String::new()));
                }
                continue;
            }
            break;
        };
        // The item's own block: the inline remainder behaves like a mapping
        // key at column `seq_indent + 2`, with continuation lines at deeper
        // indent; or it is a plain scalar.
        let inline_indent = seq_indent + 2;
        if is_mapping_entry(item) {
            let item_line = Line {
                number: line.number,
                indent: inline_indent,
                content: item.to_string(),
            };
            let mut synthetic = Vec::with_capacity(4);
            synthetic.push(item_line);
            let mut probe = *cursor + 1;
            while probe < lines.len() && lines[probe].indent > seq_indent {
                synthetic.push(Line {
                    number: lines[probe].number,
                    indent: lines[probe].indent,
                    content: lines[probe].content.clone(),
                });
                probe += 1;
            }
            let mut inner_cursor = 0_usize;
            let node = parse_mapping(&synthetic, &mut inner_cursor, inline_indent)?;
            if inner_cursor < synthetic.len() {
                return Err(DatafileError {
                    line: synthetic[inner_cursor].number,
                    message: "unexpected content inside a sequence item".to_string(),
                });
            }
            items.push(node);
            *cursor = probe;
        } else {
            items.push(YamlNode::Scalar(unquote(item)));
            *cursor += 1;
        }
    }
    if items.is_empty() {
        let line = lines
            .get(*cursor)
            .map_or_else(|| lines.last().map_or(1, |l| l.number), |l| l.number);
        return Err(DatafileError {
            line,
            message: "empty sequence block".to_string(),
        });
    }
    Ok(YamlNode::Sequence(items))
}

/// Whether a line looks like `key:` or `key: value` (mapping entry). Content
/// keeps its indent, so the check runs on the trimmed form; keys are bare
/// identifiers (`alnum`, `_`, `-`, `.`) ending at the first colon.
fn is_mapping_entry(content: &str) -> bool {
    let trimmed = content.trim_start();
    let Some(colon) = trimmed.find(':') else {
        return false;
    };
    let key = trimmed[..colon].trim();
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// Parses a mapping whose keys sit at `map_indent`.
fn parse_mapping(
    lines: &[Line],
    cursor: &mut usize,
    map_indent: usize,
) -> Result<YamlNode, DatafileError> {
    let mut entries: Vec<(String, YamlNode)> = Vec::new();
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent != map_indent {
            break;
        }
        if line.content.starts_with("- ") {
            break;
        }
        if !is_mapping_entry(&line.content) {
            return Err(DatafileError {
                line: line.number,
                message: format!("expected `key: value`, found `{}`", line.content.trim()),
            });
        }
        let trimmed_entry = line.content.trim_start();
        let colon = trimmed_entry.find(':').unwrap_or_default();
        let key = trimmed_entry[..colon].trim().to_string();
        let rest = trimmed_entry[colon + 1..].trim();
        if rest.is_empty() {
            *cursor += 1;
            if *cursor < lines.len() && lines[*cursor].indent > map_indent {
                let child = parse_block(lines, cursor, map_indent + 1)?;
                entries.push((key, child));
            } else {
                entries.push((key, YamlNode::Scalar(String::new())));
            }
        } else {
            entries.push((key, YamlNode::Scalar(unquote(rest))));
            *cursor += 1;
        }
    }
    Ok(YamlNode::Mapping(entries))
}

#[cfg(test)]
mod tests {
    use super::{DatafileError, YamlNode, parse};

    /// Fails with `err`'s message without `panic!`/`unwrap` (workspace lints).
    fn unwrap_doc(result: Result<YamlNode, DatafileError>) -> YamlNode {
        match result {
            Ok(node) => node,
            Err(err) => {
                assert!(err.to_string().is_empty(), "parse failed: {err}");
                YamlNode::Mapping(Vec::new())
            }
        }
    }

    #[test]
    fn parses_scalars_quoting_and_comments() {
        let doc = unwrap_doc(parse(
            "# header comment\nname: ContextBraid\nquoted: 'a, b (c)'\ndouble: \"x: y\" # trailing\n",
        ));
        let YamlNode::Mapping(entries) = &doc else {
            assert!(doc.as_mapping().is_some(), "expected a mapping document");
            return;
        };
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[0],
            ("name".into(), YamlNode::Scalar("ContextBraid".into()))
        );
        assert_eq!(
            entries[1],
            ("quoted".into(), YamlNode::Scalar("a, b (c)".into()))
        );
        assert_eq!(
            entries[2],
            ("double".into(), YamlNode::Scalar("x: y".into()))
        );
    }

    #[test]
    fn parses_nested_sequence_of_mappings() {
        let doc = unwrap_doc(parse(
            "registry:\n  - code: E1001\n    title: Frame limit exceeded\n  - code: E1002\n    title: Malformed JSON\n",
        ));
        let empty: Vec<YamlNode> = Vec::new();
        let registry = doc
            .get("registry")
            .and_then(YamlNode::as_sequence)
            .unwrap_or(&empty);
        assert_eq!(registry.len(), 2);
        assert_eq!(
            registry[0].get("code").and_then(YamlNode::as_scalar),
            Some("E1001")
        );
        assert_eq!(
            registry[1].get("title").and_then(YamlNode::as_scalar),
            Some("Malformed JSON")
        );
    }

    #[test]
    fn parses_sequence_of_scalars_under_a_key() {
        let doc = unwrap_doc(parse("names:\n  - claude\n  - aider\nempty:\n"));
        let empty: Vec<YamlNode> = Vec::new();
        let names = doc
            .get("names")
            .and_then(YamlNode::as_sequence)
            .unwrap_or(&empty);
        assert_eq!(names.len(), 2);
        assert_eq!(names[1].as_scalar(), Some("aider"));
        assert_eq!(doc.get("empty").and_then(YamlNode::as_scalar), Some(""));
    }

    #[test]
    fn rejects_tab_indentation() {
        let Err(err) = parse("a:\n\t- x") else {
            unreachable!("tabs must be rejected");
        };
        assert!(err.to_string().contains("tab"), "{err}");
    }

    #[test]
    fn rejects_malformed_entry() {
        // A mapping key with a space is not a valid dialect key.
        let Err(err) = parse("registry:\n  bad key: E1001\n") else {
            unreachable!("bad key must fail");
        };
        assert!(err.to_string().contains("expected `key: value`"), "{err}");
    }

    /// The committed error-code registry parses and carries every required
    /// field for all 23 registry codes (M5 §9 base + the E1005 append).
    #[test]
    fn committed_error_code_registry_parses_with_required_fields() {
        let manifest = env!("CARGO_MANIFEST_DIR");
        let path = std::path::Path::new(manifest)
            .ancestors()
            .nth(2)
            .map_or_else(
                || std::path::PathBuf::from("."),
                std::path::Path::to_path_buf,
            )
            .join("schema/error_codes.yaml");
        let read_failed = match std::fs::read_to_string(&path) {
            Ok(_) => String::new(),
            Err(err) => format!("reading {}: {err}", path.display()),
        };
        assert!(read_failed.is_empty(), "{read_failed}");
        let source = std::fs::read_to_string(&path).unwrap_or_default();
        let doc = unwrap_doc(parse(&source));
        let empty: Vec<YamlNode> = Vec::new();
        let registry = doc
            .get("registry")
            .and_then(YamlNode::as_sequence)
            .unwrap_or(&empty);
        assert!(!registry.is_empty(), "registry sequence missing");
        assert_eq!(
            registry.len(),
            25,
            "M5 §9 base 22 codes + the E1005 in-class append + the E4005 ASP rate-limit entry \
             (M54) + the E4006 target-not-found entry (M113)"
        );
        for entry in registry {
            for field in [
                "code",
                "range",
                "title",
                "explanation",
                "remedy",
                "doc",
                "title_fr",
                "remedy_fr",
                "title_de",
                "remedy_de",
                "title_es",
                "remedy_es",
                "title_ja",
                "remedy_ja",
                "title_ko",
                "remedy_ko",
                "title_zh-CN",
                "remedy_zh-CN",
            ] {
                let value = entry.get(field).and_then(YamlNode::as_scalar);
                assert!(
                    value.is_some_and(|v| !v.is_empty()),
                    "{field} missing for {}",
                    entry
                        .get("code")
                        .and_then(YamlNode::as_scalar)
                        .unwrap_or("?")
                );
            }
        }
    }
}
