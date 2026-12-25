//! Swift protocol-model generation (M90 T1, `docs/milestones/M90.md`):
//! `schema/protocol.v2.json` is the single source of truth; `cargo run -p
//! xtask -- codegen` additionally emits the Codable twin of
//! `packages/client/src/types.ts`'s protocol section to
//! `schema/generated/ProtocolV2.swift` and the client package copy
//! (`packages/swift-client/Sources/BraidClient/Generated/ProtocolV2.swift`).
//! The `codegen --check` CI drift gate pins both bytes (M90 A2: "Codegen
//! drift check covers Swift").
//!
//! Scope guard: the projection covers the session/dashboard/config closure
//! the native app speaks. Root types not in `schema/protocol.v2.json`
//! (`RepoEntry`, `RepoListResult`, `EditorCatalogEntry` — the M59/M66
//! catalogue types never joined the M6 projection) are hand-mirrored in
//! `packages/swift-client/Sources/BraidClient/BraidModels.swift` next to the
//! domain payloads, exactly like the TS client hand-mirrors its domain
//! section. `EXPECTED_EXTERNAL_TYPES` pins that split: an unexpected
//! external `$ref` fails codegen instead of silently emitting a broken
//! Swift type.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::fmt::Write as _;

/// The protocol.v2.json types the Swift projection starts from (the
/// session/dashboard/config surface M90 T2's client and the M90 A1 debug
/// view speak). Discovery order does not matter: the emitter sorts names.
pub const ROOT_TYPES: [&str; 83] = [
    "CompatibilityStatus",
    "CompatibilityVerdict",
    "ClientRole",
    "ConfigDescribeResult",
    "ConfigExportResult",
    "ConfigGetResult",
    // M97 (`docs/milestones/M97.md`): the permissions center's honest
    // read joins the Swift projection — the tri-state probe answer, the
    // per-permission row catalogue and the T2 stale-grant flag. The
    // empty `PermissionsDescribeParams` stays out like the other knob-less
    // params (the client sends no params, the `config.describe` idiom).
    "PermissionsDescribeResult",
    "PermissionEntry",
    "PermissionKind",
    "PermissionState",
    // M96 slice 3 (`docs/milestones/M96.md` T4): the settings document
    // seam — import and the restore-defaults reset join the Swift
    // projection beside the export they round-trip with.
    "ConfigImportParams",
    "ConfigImportResult",
    "ConfigResetParams",
    "ConfigResetResult",
    // M96 T2 slice 2 (`docs/milestones/M96.md`): the settings window's
    // per-root write seam and the two pane catalogue reads join the Swift
    // projection.
    "ConfigRootOptionsSetParams",
    "ConfigRootOptionsSetResult",
    "PlatformCatalogueResult",
    "AgentCatalogEntry",
    "BrowserCatalogEntry",
    "TerminalCatalogEntry",
    "NotificationPoliciesResult",
    "PolicyPreviewEntry",
    "ConfigSectionLayer",
    "ConfigSectionProvenance",
    "ConfigSetResult",
    "DashboardPatch",
    "DashboardPatchOp",
    "DashboardPayload",
    "DashboardSubscribeParams",
    "DashboardSubscribeResult",
    "DashboardUnsubscribeParams",
    "DashboardUpdatedEvent",
    "Envelope",
    "EnvelopeKind",
    "ProtocolError",
    "SessionCapabilities",
    "SessionOpenParams",
    "SessionPingResult",
    "SessionSummary",
    // M95 (`docs/milestones/M95.md`): the session detail surface — the
    // timeline read plus the apply/worktree/copy-pack action verbs.
    "SessionTimelineParams",
    "SessionTimelineResult",
    "ArtifactApplyParams",
    "ArtifactApplyResult",
    // M139 (`docs/milestones/M139.md`): the artifact inbox UI's verbs join
    // the Swift projection — the bounded preview payload (the tree page +
    // the honest totals/truncation flags), the stored-path read and the
    // three file actions over the daemon's opener seam.
    "ArtifactPreviewParams",
    "ArtifactPreviewResult",
    "ArtifactPreviewEntry",
    "ArtifactPathParams",
    "ArtifactPathResult",
    "ArtifactOpenParams",
    "ArtifactOpenResult",
    "ArtifactRevealParams",
    "ArtifactRevealResult",
    "ArtifactExportParams",
    "ArtifactExportResult",
    "PackBuildParams",
    "PackBuildResult",
    // M96 T2 (`docs/milestones/M96.md`): the Repositories pane's discovered
    // preview rides the M66 `repo.list` catalogue.
    "RepoEntry",
    "RepoListResult",
    "WorktreeCreateParams",
    "WorktreeCreateResult",
    // M98 (`docs/milestones/M98.md`): the shortcuts family joins the Swift
    // projection — the action catalogue (locale keys, help sentences, the
    // T3 Raycast instructions), the effective bindings and the per-binding
    // write seam. The empty `ShortcutsDescribeParams` stays out like the
    // other knob-less params (the client sends no params, the
    // `config.describe` idiom).
    "ShortcutsDescribeResult",
    "ShortcutsActionEntry",
    "ShortcutsBinding",
    "ShortcutsSetParams",
    "ShortcutsSetResult",
    // M111 T1 (`docs/milestones/M111.md`): the app channel's subscribe
    // answer joins the Swift projection — the app's delivery service
    // decodes it and routes the `notify.deliver` events. The empty
    // `NotifySubscribeParams` stays out like the other knob-less params
    // (the client sends no params).
    "NotifySubscribeResult",
    // M117 (`docs/milestones/M117.md`): the Focus Filter intent's
    // apply/revert joins the Swift projection — the client's
    // `applyFocusMode` verb sends the params, the result twin decodes the
    // honest outcome, and the `FocusStateView` rides the additive
    // `active_focus` field of `NotificationPoliciesResult` (INV-15).
    "NotificationsFocusParams",
    "NotificationsFocusResult",
    "FocusStateView",
    // M152 (`docs/milestones/M152.md`): the session-notes family joins
    // the Swift projection — the note/bookmark verbs the session-detail
    // notes section consumes (the empty `NoteDeleteResult`-class results
    // stay in: they carry the honest `deleted` flag the UI renders).
    "NoteListParams",
    "NoteListResult",
    "NotePutParams",
    "NotePutResult",
    "NoteDeleteParams",
    "NoteDeleteResult",
    "NoteSearchParams",
    "NoteSearchResult",
    "NoteExportParams",
    "NoteExportResult",
    "BookmarkPutParams",
    "BookmarkPutResult",
    "BookmarkDeleteParams",
    "BookmarkDeleteResult",
];

/// The `$ref`s outside `schema/protocol.v2.json` the closure is allowed to
/// hit — exactly the types hand-mirrored in the client package's
/// `BraidModels.swift` that generated code references by name (the
/// `ProjectWorkspace` domain graph root, the two session enums and the
/// settings-catalogue entry that never joined the M6 schema projection;
/// schemars inlines their full definitions into each carrier type's
/// `$defs`, which this emitter ignores in favour of the authoritative
/// hand mirror). The remaining domain payloads (`TabContextPayload`,
/// `MergedPr`, …) are mirrored for `ProjectWorkspace`'s own fields and
/// stay outside this contract. Codegen fails when the closure hits
/// anything else (a new domain payload → extend the mirror) and when one
/// of these stops being referenced (a stale mirror → prune it).
pub const EXPECTED_EXTERNAL_TYPES: [&str; 6] = [
    "EditorCatalogEntry",
    "ProjectWorkspace",
    "SessionKind",
    "SessionStatus",
    // M152 (`docs/milestones/M152.md`): the note/bookmark documents stay
    // hand-mirrored Swift-side (the M1 crate boundary — the domain graph
    // lives in braid-model, the client mirrors it); their nested
    // `NoteLink`/`NoteLinkKind`/`BookmarkKind` shapes are structurally
    // inlined inside these two documents, so only the roots join the
    // external contract.
    "SessionNote",
    "SessionBookmark",
];

/// One rendered Swift property: `swift_type` is the base type expression,
/// `optional` is true when the field is outside the schema's `required`
/// list or the schema node is nullable (`Option<T>` on the Rust side).
struct Property {
    name: String,
    swift_type: String,
    optional: bool,
    doc: Option<String>,
}

/// Renders the Swift Codable module for the protocol closure of
/// `schema_json` (the exact bytes `codegen` writes into
/// `schema/generated/ProtocolV2.swift`).
///
/// # Errors
/// When the schema is malformed, a root type is missing, the closure hits
/// an external `$ref` outside [`EXPECTED_EXTERNAL_TYPES`], an expected
/// external type stops being referenced, or a closure type uses a shape the
/// emitter does not cover (multi-branch `anyOf`/`oneOf`, nested anonymous
/// objects — the session/dashboard surface is plain objects, string enums,
/// nullable refs and any-shape JSON; a new shape needs the emitter extended,
/// not a silently wrong projection).
pub fn swift_module(schema_json: &str) -> Result<String> {
    let schema: Value =
        serde_json::from_str(schema_json).context("protocol.v2.json is not valid JSON")?;
    let types: &serde_json::Map<String, Value> = schema
        .get("types")
        .and_then(Value::as_object)
        .context("protocol.v2.json carries no `types` map")?;

    for root in ROOT_TYPES {
        if !types.contains_key(root) {
            bail!("schema root `{root}` is missing from protocol.v2.json");
        }
    }

    let (body, external) = emit_closure_module(types)?;
    check_mirror_contract(&external)?;
    Ok(body)
}

/// The closure walk and Swift emission for an already-validated types map
/// (the fixture-backed unit tests target this so they can use a four-type
/// schema). Returns the emitted bytes plus the out-of-map `$ref` names the
/// closure hit, for [`check_mirror_contract`].
fn emit_closure_module(types: &serde_json::Map<String, Value>) -> Result<(String, Vec<String>)> {
    let mut reachable: Vec<&str> = Vec::new();
    let mut external: Vec<&str> = Vec::new();
    collect_closure(types, &mut reachable, &mut external)?;

    let mut out = String::with_capacity(24_000);
    out.push_str(
        "// Generated by `cargo run -p xtask -- codegen` from schema/protocol.v2.json
// (M90 T1) — do not edit. Swift twin of the protocol section of
// `packages/client/src/types.ts`; the domain payloads it references live in
// `Sources/BraidClient/BraidModels.swift`. Drift is pinned by the
// `codegen --check` gate (M90 A2). REQ-008: unknown wire fields are
// tolerated — synthesized Codable decoding simply ignores them.

import Foundation

",
    );
    out.push_str(&render_json_value());
    // The walk order is a breadth-first `$ref` closure; sorting makes the
    // emitted byte order independent of it.
    let mut sorted: Vec<&str> = reachable.clone();
    sorted.sort_unstable();
    for name in sorted {
        let node = types
            .get(name)
            .context("closure type vanished between passes")?;
        out.push_str(&render_type(name, node)?);
        out.push('\n');
    }
    Ok((
        out,
        external.iter().map(|name| (*name).to_string()).collect(),
    ))
}

/// The `BraidModels.swift` mirror contract: every out-of-map `$ref` the
/// closure hit must be a mirrored type, and every mirrored type must still
/// be referenced (a stale mirror entry is drift the same way an unmirrored
/// payload is).
fn check_mirror_contract(external: &[String]) -> Result<()> {
    for name in external {
        if !EXPECTED_EXTERNAL_TYPES.contains(&name.as_str()) {
            bail!(
                "closure hits external `$ref` `{name}` which BraidModels.swift does not mirror — \
                 hand-mirror the domain payload or extend schema_types! in xtask"
            );
        }
    }
    let mut missed_external: Vec<&str> = EXPECTED_EXTERNAL_TYPES
        .iter()
        .copied()
        .filter(|expected| !external.iter().any(|name| name == *expected))
        .collect();
    if !missed_external.is_empty() {
        missed_external.sort_unstable();
        bail!(
            "expected external types no longer referenced by the closure — \
             prune them from BraidModels.swift and EXPECTED_EXTERNAL_TYPES: {missed_external:?}"
        );
    }
    Ok(())
}

/// Breadth-first `$ref` closure from [`ROOT_TYPES`], recording out-of-map
/// references into `external` and validating them against
/// [`EXPECTED_EXTERNAL_TYPES`].
fn collect_closure<'a>(
    types: &'a serde_json::Map<String, Value>,
    reachable: &mut Vec<&'a str>,
    external: &mut Vec<&'a str>,
) -> Result<()> {
    let mut queue: Vec<&str> = ROOT_TYPES
        .into_iter()
        .filter(|root| types.contains_key(*root))
        .collect();
    while let Some(name) = queue.pop() {
        if reachable.contains(&name) {
            continue;
        }
        reachable.push(name);
        let node = types
            .get(name)
            .context("closure referenced a type missing from the types map")?;
        collect_refs(node, types, &mut queue, external)?;
    }
    for name in external.iter() {
        if !EXPECTED_EXTERNAL_TYPES.contains(name) {
            bail!(
                "closure hits external `$ref` `{name}` which BraidModels.swift does not mirror — \
                 hand-mirror the domain payload or extend schema_types! in xtask"
            );
        }
    }
    Ok(())
}

/// Walks one schema node collecting `$ref` targets: in-map targets are
/// queued for the closure, out-of-map targets are recorded as external.
/// Refs resolve by their final path segment regardless of the fragment
/// (`#/types/…` roots vs the per-type inline `$defs` copies schemars
/// emits — the top-level type of the same name is authoritative).
fn collect_refs<'a>(
    node: &'a Value,
    types: &'a serde_json::Map<String, Value>,
    queue: &mut Vec<&'a str>,
    external: &mut Vec<&'a str>,
) -> Result<()> {
    if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let name = ref_target(reference)?;
        if types.contains_key(name) {
            queue.push(name);
        } else {
            external.push(name);
        }
        return Ok(());
    }
    // Descend through the compositional and container keys so every nested
    // `$ref` is seen (doc-commented unit enums project as `oneOf` consts —
    // those carry no refs and are rejected at render time instead).
    for key in ["oneOf", "anyOf", "allOf", "items", "additionalProperties"] {
        match node.get(key) {
            Some(Value::Array(items)) => {
                for item in items {
                    collect_refs(item, types, queue, external)?;
                }
            }
            Some(child @ Value::Object(_)) => collect_refs(child, types, queue, external)?,
            _ => {}
        }
    }
    if let Some(properties) = node.get("properties").and_then(Value::as_object) {
        for property in properties.values() {
            collect_refs(property, types, queue, external)?;
        }
    }
    Ok(())
}

/// The final path segment of a `$ref` (e.g. `#/types/EnvelopeKind` and
/// `#/ $defs/EnvelopeKind` both resolve to `EnvelopeKind`).
fn ref_target(reference: &str) -> Result<&str> {
    reference
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .context("empty `$ref` in the schema")
}

/// Renders the schema-free `JSONValue` box the envelope's
/// `serde_json::Value` fields decode into.
fn render_json_value() -> String {
    "
/// The JSON any-shape (`serde_json::Value` on the wire): the envelope's
/// `params`/`result`/`data` fields decode into this so unknown future
/// payloads need no envelope change (REQ-008).
public enum JSONValue: Codable, Sendable, Equatable {
  case null
  case bool(Bool)
  case int(Int64)
  case double(Double)
  case string(String)
  case array([JSONValue])
  case object([String: JSONValue])

  /// The object payload, for request construction and field extraction.
  public var objectValue: [String: JSONValue]? {
    if case let .object(map) = self { return map }
    return nil
  }

  /// The string payload (`method`/`event` extraction helpers).
  public var stringValue: String? {
    if case let .string(value) = self { return value }
    return nil
  }

  /// Convenience constructor for request `params`.
  public init(_ value: [String: JSONValue]) {
    self = .object(value)
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.singleValueContainer()
    if container.decodeNil() {
      self = .null
    } else if let value = try? container.decode(Bool.self) {
      self = .bool(value)
    } else if let value = try? container.decode(Int64.self) {
      self = .int(value)
    } else if let value = try? container.decode(Double.self) {
      self = .double(value)
    } else if let value = try? container.decode(String.self) {
      self = .string(value)
    } else if let value = try? container.decode([JSONValue].self) {
      self = .array(value)
    } else if let value = try? container.decode([String: JSONValue].self) {
      self = .object(value)
    } else {
      throw DecodingError.typeMismatch(
        JSONValue.self,
        DecodingError.Context(
          codingPath: container.codingPath,
          debugDescription: \"unsupported JSON payload\"
        )
      )
    }
  }

  public func encode(to encoder: Encoder) throws {
    var container = encoder.singleValueContainer()
    switch self {
    case .null: try container.encodeNil()
    case let .bool(value): try container.encode(value)
    case let .int(value): try container.encode(value)
    case let .double(value): try container.encode(value)
    case let .string(value): try container.encode(value)
    case let .array(value): try container.encode(value)
    case let .object(value): try container.encode(value)
    }
  }
}

"
    .to_string()
}

/// Renders one closure type: a `String`-backed enum for the schema's string
/// enums, a `Codable` struct for objects. Anything else is rejected loudly
/// (see [`swift_module`]).
fn render_type(name: &str, node: &Value) -> Result<String> {
    let doc = sanitize_doc(node.get("description").and_then(Value::as_str));
    if let Some(cases) = string_enum_cases(node)? {
        let mut out = String::with_capacity(400);
        push_doc(&mut out, doc.as_deref());
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "public enum {name}: String, Codable, Sendable, CaseIterable {{"
        );
        for value in &cases {
            // String writes are infallible (std::fmt::Write on String).
            let _ = writeln!(out, "  case {value}");
        }
        out.push_str("}\n");
        return Ok(out);
    }
    let properties = node
        .get("properties")
        .and_then(Value::as_object)
        .with_context(|| format!("type `{name}` is neither a string enum nor an object"))?;
    let required: Vec<&str> = node
        .get("required")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |entries| {
            entries.iter().filter_map(Value::as_str).collect()
        });
    let mut rendered: Vec<Property> = Vec::with_capacity(properties.len());
    for (property_name, property_schema) in properties {
        let (base_type, nullable) = swift_type_of(property_schema)?;
        rendered.push(Property {
            name: property_name.clone(),
            swift_type: base_type,
            // A `null`-able schema node (`Option<T>` on the Rust side) stays
            // optional even when schemars lists it required; missing optional
            // fields decode as `nil` (REQ-008 tolerance).
            optional: nullable || !required.contains(&property_name.as_str()),
            doc: sanitize_doc(property_schema.get("description").and_then(Value::as_str)),
        });
    }
    let mut out = String::with_capacity(1_600);
    push_doc(&mut out, doc.as_deref());
    // String writes are infallible (std::fmt::Write on String).
    let _ = writeln!(out, "public struct {name}: Codable, Sendable, Equatable {{");
    for property in &rendered {
        let optional_marker = if property.optional { "?" } else { "" };
        push_doc(&mut out, property.doc.as_deref());
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "  public var {}: {}{}",
            escaped_identifier(&property.name),
            property.swift_type,
            optional_marker
        );
        out.push('\n');
    }
    // An explicit public memberwise constructor: synthesized memberwise
    // inits are internal, and previews/tests (BraidClientFake, golden
    // fixtures) construct payloads directly.
    let parameters = rendered
        .iter()
        .map(|property| {
            let optional_marker = if property.optional { "?" } else { "" };
            format!(
                "{}: {}{}",
                escaped_identifier(&property.name),
                property.swift_type,
                optional_marker
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    // String writes are infallible (std::fmt::Write on String).
    let _ = writeln!(out, "  public init({parameters}) {{");
    for property in &rendered {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "    self.{} = {}",
            escaped_identifier(&property.name),
            escaped_identifier(&property.name)
        );
    }
    out.push_str("  }\n");
    // Swift requires a *complete* CodingKeys enum: a partial one (only
    // the renamed cases) fails Codable synthesis for every other
    // property, so every property gets a case — identity for plain
    // `lower_snake_case` names, the wire name for escaped ones.
    if !rendered.is_empty() {
        out.push_str("  private enum CodingKeys: String, CodingKey {\n");
        for property in &rendered {
            let escaped = escaped_identifier(&property.name);
            if escaped == property.name {
                // String writes are infallible (std::fmt::Write on String).
                let _ = writeln!(out, "    case {}", property.name);
            } else {
                // String writes are infallible (std::fmt::Write on String).
                let _ = writeln!(out, "    case {} = \"{}\"", escaped, property.name);
            }
        }
        out.push_str("  }\n");
    }
    out.push_str("}\n");
    Ok(out)
}

/// The enum cases of a `{"type":"string","enum":[…]}` schema node, or `None`
/// when the node is not a string enum.
fn string_enum_cases(node: &Value) -> Result<Option<Vec<String>>> {
    let is_string = node.get("type").and_then(Value::as_str) == Some("string");
    let Some(values) = node.get("enum").and_then(Value::as_array) else {
        return Ok(None);
    };
    if !is_string {
        return Ok(None);
    }
    let mut cases = Vec::with_capacity(values.len());
    for value in values {
        let raw = value
            .as_str()
            .with_context(|| format!("non-string enum value `{value}` in the schema"))?
            .to_string();
        cases.push(escaped_identifier(&raw));
    }
    Ok(Some(cases))
}

/// The Swift type expression for one property schema node plus whether the
/// node is nullable (Rust `Option<T>`): `anyOf: [$ref, null]` and
/// `type: [T, "null"]` both project as `T?` at the call site.
fn swift_type_of(node: &Value) -> Result<(String, bool)> {
    if node.get("$ref").is_some() {
        let reference = node
            .get("$ref")
            .and_then(Value::as_str)
            .context("empty `$ref`")?;
        return Ok((ref_target(reference)?.to_string(), false));
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(branches) = node.get(key).and_then(Value::as_array) {
            let non_null: Vec<&Value> = branches
                .iter()
                .filter(|branch| branch.get("type").and_then(Value::as_str) != Some("null"))
                .collect();
            if non_null.len() == 1 {
                let (inner, _) = swift_type_of(non_null[0])?;
                return Ok((inner, true));
            }
            // `serde_json::Value` projects as a description-only node, so a
            // multi-branch composition here is an unknown shape — reject it.
            bail!("multi-branch {key} in the closure: {node}");
        }
    }
    match node.get("type") {
        // `Option<String>` projects as `type: ["string", "null"]`.
        Some(Value::Array(kinds)) => {
            let non_null: Vec<&str> = kinds
                .iter()
                .filter_map(Value::as_str)
                .filter(|kind| *kind != "null")
                .collect();
            if non_null.len() == 1 {
                let mut inner = node.clone();
                inner["type"] = Value::String(non_null[0].to_string());
                let (base, _) = swift_type_of(&inner)?;
                return Ok((base, true));
            }
            bail!("multi-type schema node in the closure: {node}");
        }
        Some(Value::String(kind)) => match kind.as_str() {
            "string" => Ok(("String".to_string(), false)),
            "number" => Ok(("Double".to_string(), false)),
            "boolean" => Ok(("Bool".to_string(), false)),
            "integer" => Ok((integer_type(node), false)),
            "array" => {
                let items = node.get("items").context("array schema without `items`")?;
                let (item_type, _) = swift_type_of(items)?;
                Ok((format!("[{item_type}]"), false))
            }
            "object" => {
                if let Some(additional) = node.get("additionalProperties")
                    && additional.as_bool() != Some(true)
                {
                    let (value_type, _) = swift_type_of(additional)?;
                    return Ok((format!("[String: {value_type}]"), false));
                }
                bail!("nested anonymous object in the closure — lift it to a named type");
            }
            _ => bail!("unsupported schema type `{kind}` in the closure"),
        },
        // Description-only nodes (`serde_json::Value`, schema `{}`/`true`):
        // the JSON any-shape.
        _ => Ok(("JSONValue".to_string(), false)),
    }
}

/// The Swift integer type for a schema `integer` node: schemars projects the
/// Rust widths as `format` hints; an absent format is the conservative
/// `Int64`.
fn integer_type(node: &Value) -> String {
    match node.get("format").and_then(Value::as_str) {
        Some("uint8" | "uint16") => "UInt16",
        Some("uint32") => "UInt32",
        Some("uint64" | "uint" | "uint128") => "UInt64",
        Some("int8") => "Int8",
        Some("int16") => "Int16",
        Some("int32") => "Int32",
        _ => "Int64",
    }
    .to_string()
}

/// Renders the wire name as a legal Swift identifier: reserved words (and
/// anything starting with a digit) are wrapped in backticks. Plain
/// `lower_snake_case` names are legal Swift and need no `CodingKeys`.
fn escaped_identifier(wire_name: &str) -> String {
    let reserved = [
        "protocol",
        "case",
        "class",
        "default",
        "enum",
        "extension",
        "func",
        "import",
        "init",
        "inout",
        "internal",
        "let",
        "operator",
        "private",
        "public",
        "static",
        "struct",
        "subscript",
        "typealias",
        "var",
        "in",
        "is",
        "for",
        "while",
        "repeat",
        "return",
        "self",
        "super",
        "switch",
        "throw",
        "throws",
        "try",
        "where",
        "if",
        "else",
        "guard",
        "defer",
        "do",
        "break",
        "continue",
        "fallthrough",
        "as",
        "nil",
        "true",
        "false",
    ];
    if reserved.contains(&wire_name) || wire_name.chars().next().is_some_and(char::is_numeric) {
        format!("`{wire_name}`")
    } else {
        wire_name.to_string()
    }
}

/// Flattens a schema description into a single-line Swift doc comment
/// (schemars descriptions carry the Rust doc comments, including newlines).
fn sanitize_doc(description: Option<&str>) -> Option<String> {
    let raw = description?.trim();
    if raw.is_empty() {
        return None;
    }
    let mut line = raw
        .split(['\n', '\r'])
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    if line.len() > 240 {
        let mut cut = 240;
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
        line.push('…');
    }
    Some(line)
}

/// Pushes a `///` doc comment (or nothing) onto the output.
fn push_doc(out: &mut String, doc: Option<&str>) {
    if let Some(line) = doc {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(out, "/// {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EXPECTED_EXTERNAL_TYPES, ROOT_TYPES, Value, check_mirror_contract, emit_closure_module,
        swift_module,
    };

    /// A minimal but shape-faithful schema: one string enum, one object with
    /// a `$ref`, an external domain ref, an any-shape field, a nullable
    /// `anyOf` ref and a reserved-word property.
    const FIXTURE: &str = r##"{
      "types": {
        "Envelope": {
          "type": "object",
          "description": "Wire envelope (REQ-001).\nSecond line.",
          "properties": {
            "v": {"type": "integer", "format": "uint16"},
            "kind": {"$ref": "#/types/EnvelopeKind"},
            "params": {"description": "Request parameters (REQ-005)."},
            "payload": {"anyOf": [{"$ref": "#/types/ProjectWorkspace"}, {"type": "null"}]},
            "ts": {"type": ["integer", "null"], "format": "uint64"}
          },
          "required": ["v", "kind"]
        },
        "EnvelopeKind": {
          "type": "string",
          "enum": ["request", "response", "event", "error"]
        },
        "SessionCapabilities": {
          "type": "object",
          "properties": {
            "protocol": {"type": "string"},
            "heartbeat_ms": {"type": "integer", "format": "uint64"}
          },
          "required": ["protocol", "heartbeat_ms"]
        },
        "ProjectWorkspace": {
          "type": "object",
          "properties": {"repo_name": {"type": "string"}},
          "required": ["repo_name"]
        }
      }
    }"##;

    /// Parses a fixture's `types` map for [`emit_closure_module`].
    fn fixture_types(json: &str) -> serde_json::Map<String, Value> {
        let schema: Value = serde_json::from_str(json).unwrap_or(Value::Null);
        schema
            .get("types")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn fixture_is_within_the_expected_external_set() {
        assert!(ROOT_TYPES.contains(&"Envelope"));
        assert!(EXPECTED_EXTERNAL_TYPES.contains(&"ProjectWorkspace"));
    }

    #[test]
    fn renders_structs_enums_and_json_value() {
        let (out, _) = emit_closure_module(&fixture_types(FIXTURE)).unwrap_or_default();
        assert!(out.contains("public enum JSONValue: Codable, Sendable, Equatable"));
        assert!(out.contains("public struct Envelope: Codable, Sendable, Equatable"));
        assert!(out.contains("public enum EnvelopeKind: String, Codable, Sendable, CaseIterable"));
        assert!(out.contains("  case request"));
        // Required vs optional projection: `v` is required, `params` is an
        // any-shape optional, `payload` is a nullable `anyOf` ref, `ts` a
        // nullable integer array-type.
        assert!(out.contains("  public var v: UInt16"));
        assert!(out.contains("  public var params: JSONValue?"));
        assert!(out.contains("  public var payload: ProjectWorkspace?"));
        assert!(out.contains("  public var ts: UInt64?"));
        // Doc comments survive sanitization (newlines flattened).
        assert!(out.contains("/// Wire envelope (REQ-001). Second line."));
    }

    #[test]
    fn escapes_reserved_word_properties() {
        let (out, _) = emit_closure_module(&fixture_types(FIXTURE)).unwrap_or_default();
        assert!(out.contains("  public var `protocol`: String"));
        assert!(out.contains("    case `protocol` = \"protocol\""));
        // Every struct carries an explicit public memberwise constructor;
        // reserved words stay escaped inside it (the fixture's two-field
        // SessionCapabilities).
        assert!(out.contains("  public init(heartbeat_ms: UInt64, `protocol`: String) {"));
    }

    #[test]
    fn unexpected_external_ref_fails() {
        // Rename only the `$ref` (not the type definition) so the closure
        // hits an out-of-map payload the mirror does not cover.
        let schema = FIXTURE.replace("#/types/ProjectWorkspace", "#/types/UnknownDomainPayload");
        let message = emit_closure_module(&fixture_types(&schema))
            .err()
            .map_or_else(String::new, |err| err.to_string());
        assert!(message.contains("UnknownDomainPayload"), "got: {message}");
    }

    #[test]
    fn stale_expected_external_fails() {
        // Only `ProjectWorkspace` referenced: the other mirrored types are
        // stale mirror entries, which the contract treats as drift (prune
        // them).
        let message = check_mirror_contract(&["ProjectWorkspace".to_string()])
            .err()
            .map_or_else(String::new, |err| err.to_string());
        assert!(
            message.contains("no longer referenced") && message.contains("SessionKind"),
            "got: {message}"
        );
    }

    #[test]
    fn missing_root_fails() {
        let schema = FIXTURE.replace("\"SessionCapabilities\"", "\"Renamed\"");
        let message = swift_module(&schema)
            .err()
            .map_or_else(String::new, |err| err.to_string());
        assert!(
            message.contains("is missing from protocol.v2.json"),
            "got: {message}"
        );
    }

    #[test]
    fn multi_branch_composition_fails() {
        let schema = FIXTURE.replace(
            "\"params\": {\"description\": \"Request parameters (REQ-005).\"},",
            "\"params\": {\"oneOf\": [{\"type\": \"string\"}, {\"type\": \"integer\"}]},",
        );
        let message = emit_closure_module(&fixture_types(&schema))
            .err()
            .map_or_else(String::new, |err| err.to_string());
        assert!(message.contains("multi-branch"), "got: {message}");
    }
}
