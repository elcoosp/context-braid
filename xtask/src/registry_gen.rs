//! M35 registry codegen (`docs/milestones/M35.md` T1/T2): `cargo run -p
//! xtask -- registry` compiles `registry/{platforms,browsers,editors,terminals}.yaml`
//! into the Rust tables (`crates/braid-platform/src/platform_registry.gen.rs`),
//! the extension and Raycast TypeScript constants
//! (`packages/extension/src/core/registry.gen.ts`,
//! `packages/raycast/src/registry.gen.ts`) and the README/store-listing
//! platform lists. `registry --check` regenerates in memory, fails on drift
//! (A1) and lints platform host literals outside the generated files and the
//! registry (A3).
//!
//! Parsing reuses the repo's dependency-free data-file dialect
//! (`braid_model::datafile`, the M29/M53 choice) so no YAML crate joins the
//! advisory surface (M4 T1).

use anyhow::{Context, Result, bail};
use braid_model::datafile::{self, YamlNode};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const REGISTRY_SCHEMA: &str = "context-braid/platform-registry";
const README_MARKER_BEGIN: &str =
    "<!-- BEGIN GENERATED:agent-platforms (cargo run -p xtask -- registry) -->";
const README_MARKER_END: &str = "<!-- END GENERATED:agent-platforms -->";
const STORE_MARKER_BEGIN: &str =
    "# BEGIN GENERATED:agent-platforms (cargo run -p xtask -- registry)";
const STORE_MARKER_END: &str = "# END GENERATED:agent-platforms";

/// The identity surfaces the A3 lint scans: the files that used to carry the
/// five hand-written detectors plus the sensing/identity sources. Test
/// modules, comments and generated files are exempt.
const A3_SCAN_PATHS: &[&str] = &[
    "packages/extension/src/core/origins.ts",
    "packages/extension/src/core/signal_engine.ts",
    "packages/extension/src/core/tab_signal.ts",
    "packages/extension/entrypoints/content/index.ts",
    "packages/extension/entrypoints/background/index.ts",
    "packages/raycast/src/index.tsx",
    "packages/raycast/src/menu-bar.tsx",
    "packages/raycast/src/brandIcons.ts",
    "crates/braid-platform/src/notify.rs",
    "crates/braid-platform/src/editor.rs",
    "crates/braid-platform/src/platform_registry.rs",
    "crates/braid-daemon/src/chaos.rs",
];

/// One AI-agent platform identity (T1: id, display name, icon, host rules,
/// adapter id, notification labels).
struct Platform {
    id: String,
    title_token: Option<String>,
    /// M112 T1/A1 (`docs/milestones/M112.md`): the document-title suffixes
    /// the platform appends (`titleSuffixes`) — the notification body
    /// cleanup and the TS title views consume the generated list, so the
    /// vendor suffix lists live in the registry data, never in code (A1).
    title_suffixes: Vec<String>,
    display_name: String,
    adapter: Option<String>,
    raycast_only: bool,
    raycast_icon: String,
    hosts: Vec<String>,
    paths: Vec<String>,
    match_patterns: Vec<String>,
    host_permissions: Vec<String>,
    /// M41 T2/A3: the host permissions are declared OPTIONAL — they land in
    /// `optional_host_permissions` and are requested only when the user
    /// enables the platform, never at install time (INV-09).
    host_permissions_optional: bool,
    ai_mode: Option<AiMode>,
}

/// Google AI Mode classification rules (`/ai` paths or the `udm=50` search
/// deep link, M0 H-044).
struct AiMode {
    additional_hosts: Vec<String>,
    paths: Vec<String>,
    search_path: String,
    deep_link_param: String,
}

/// One browser identity (M35 T1; extension `detectBrowserName`, Raycast
/// `browserBadge`; M46 T1/T3 adds the activation and user-agent hints).
struct Browser {
    id: String,
    display_name: String,
    raycast_icon: String,
    /// macOS bundle identifier for `activate_browser_app` (M46 T3).
    bundle_id: Option<String>,
    /// Case-sensitive `navigator.userAgent` substring (M46 T1).
    ua_token: Option<String>,
    /// `navigator.userAgentData.brands` brand names.
    ua_brands: Vec<String>,
}

/// One editor identity (`resolve_editor_spec`, Raycast `editorMeta`).
struct Editor {
    id: String,
    display_name: String,
    aliases: Vec<String>,
    bundle_id: Option<String>,
    cli_app: Option<String>,
    /// CLI probe names for the registry-driven open path (M59 T1/T2).
    cli_names: Vec<String>,
    raycast_icon: String,
    is_default: bool,
    /// The M63 open-project discovery recipe (`registry/editors.yaml`
    /// `projectDiscovery`): the editor state files and project markers the
    /// `project_files.rs` strategies consume. `None` for the VS Code family,
    /// which rides its `storage.json` seam (M62).
    project_discovery: Option<ProjectDiscovery>,
}

/// One M63 discovery recipe. `kind` selects the strategy
/// (`jetbrains-xml`, `sublime-session`, `project-markers`); the codegen
/// rejects unknown values so the generated tables stay exhaustive.
struct ProjectDiscovery {
    kind: String,
    /// Vendor directories under `~/Library/Application Support` (macOS
    /// layout) and `~/.config` (XDG layout).
    roots: Vec<String>,
    /// Product-directory prefixes (`IntelliJIdea2024.2` starts with
    /// `IntelliJIdea`).
    products: Vec<String>,
    /// Repo-local markers: a leading `*.` marks a suffix glob
    /// (`*.xcodeproj`), anything else a literal directory name (`.nova`).
    markers: Vec<String>,
}

/// The M63 discovery kinds (`registry/editors.yaml`).
const DISCOVERY_KINDS: &[&str] = &["jetbrains-xml", "sublime-session", "project-markers"];

/// One terminal identity (M57/M64 seam: emulators, terminal editors and
/// multiplexers). `focus_driver` declares the M57 automation surface used
/// to raise a hosted session (see `registry/terminals.yaml`).
struct Terminal {
    id: String,
    display_name: String,
    kind: String,
    bundle_id: Option<String>,
    focus_driver: Option<String>,
    exe_names: Vec<String>,
}

/// The M57 focus-driver vocabulary (`registry/terminals.yaml`); the codegen
/// rejects unknown values so the generated tables stay exhaustive.
const FOCUS_DRIVERS: &[&str] = &[
    "applescript-tty",
    "remote-control",
    "cli",
    "title-ax",
    "none",
];

struct Registry {
    platforms: Vec<Platform>,
    browsers: Vec<Browser>,
    editors: Vec<Editor>,
    terminals: Vec<Terminal>,
}

fn scalar<'node>(node: &'node YamlNode, file: &str, key: &str) -> Result<&'node str> {
    node.as_scalar()
        .with_context(|| format!("{file}: expected scalar for `{key}`"))
}

fn str_list(node: Option<&YamlNode>, file: &str, key: &str) -> Result<Vec<String>> {
    let Some(node) = node else {
        return Ok(Vec::new());
    };
    let items = node
        .as_sequence()
        .with_context(|| format!("{file}: expected list for `{key}`"))?;
    items
        .iter()
        .map(|item| scalar(item, file, key).map(str::to_string))
        .collect()
}

fn optional_str(node: &YamlNode, file: &str, key: &str) -> Result<Option<String>> {
    match node.get(key) {
        None => Ok(None),
        Some(value) => scalar(value, file, key).map(str::to_owned).map(Some),
    }
}

fn required_str(node: &YamlNode, file: &str, key: &str) -> Result<String> {
    scalar(
        node.get(key)
            .with_context(|| format!("{file}: missing required key `{key}`"))?,
        file,
        key,
    )
    .map(str::to_owned)
}

fn flag(node: &YamlNode, file: &str, key: &str) -> Result<bool> {
    Ok(matches!(node.get(key), Some(value) if scalar(value, file, key)? == "true"))
}

impl Registry {
    fn load(root: &Path) -> Result<Self> {
        let platforms = Self::load_platforms(root)?;
        let browsers = Self::load_browsers(root)?;
        let editors = Self::load_editors(root)?;
        let terminals = Self::load_terminals(root)?;
        Ok(Self {
            platforms,
            browsers,
            editors,
            terminals,
        })
    }

    fn load_file(root: &Path, name: &str, list_key: &str) -> Result<Vec<YamlNode>> {
        let path = root.join("registry").join(name);
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let parsed =
            datafile::parse(&raw).with_context(|| format!("parsing {}", path.display()))?;
        let marker = parsed.get("schema").and_then(YamlNode::as_scalar);
        if marker != Some(REGISTRY_SCHEMA) {
            bail!(
                "{}: schema marker must be `{REGISTRY_SCHEMA}`",
                path.display()
            );
        }
        let items = parsed
            .get(list_key)
            .with_context(|| format!("{}: missing `{list_key}`", path.display()))?
            .as_sequence()
            .with_context(|| format!("{}: `{list_key}` must be a list", path.display()))?;
        Ok(items.to_vec())
    }

    fn load_platforms(root: &Path) -> Result<Vec<Platform>> {
        let file = "registry/platforms.yaml";
        let mut platforms = Vec::new();
        for item in Self::load_file(root, "platforms.yaml", "platforms")? {
            let ai_mode = match item.get("aiMode") {
                None => None,
                Some(ai) => Some(AiMode {
                    additional_hosts: str_list(ai.get("additionalHosts"), file, "additionalHosts")?,
                    paths: str_list(ai.get("paths"), file, "paths")?,
                    search_path: optional_str(ai, file, "searchPath")?
                        .with_context(|| format!("{file}: aiMode.searchPath is required"))?,
                    deep_link_param: optional_str(ai, file, "deepLinkParam")?
                        .with_context(|| format!("{file}: aiMode.deepLinkParam is required"))?,
                }),
            };
            let match_patterns = str_list(item.get("matchPatterns"), file, "matchPatterns")?;
            let host_permissions = match item.get("hostPermissions") {
                None => match_patterns.clone(),
                Some(permissions) => str_list(Some(permissions), file, "hostPermissions")?,
            };
            platforms.push(Platform {
                id: required_str(&item, file, "id")?,
                display_name: required_str(&item, file, "displayName")?,
                title_token: optional_str(&item, file, "titleToken")?,
                title_suffixes: str_list(item.get("titleSuffixes"), file, "titleSuffixes")?,
                adapter: optional_str(&item, file, "adapter")?,
                raycast_only: flag(&item, file, "raycastOnly")?,
                raycast_icon: required_str(&item, file, "raycastIcon")?,
                hosts: str_list(item.get("hosts"), file, "hosts")?,
                paths: str_list(item.get("paths"), file, "paths")?,
                match_patterns,
                host_permissions,
                host_permissions_optional: flag(&item, file, "hostPermissionsOptional")?,
                ai_mode,
            });
        }
        Ok(platforms)
    }

    fn load_browsers(root: &Path) -> Result<Vec<Browser>> {
        let file = "registry/browsers.yaml";
        let mut browsers = Vec::new();
        for item in Self::load_file(root, "browsers.yaml", "browsers")? {
            browsers.push(Browser {
                id: required_str(&item, file, "id")?,
                display_name: required_str(&item, file, "displayName")?,
                raycast_icon: required_str(&item, file, "raycastIcon")?,
                bundle_id: optional_str(&item, file, "bundleId")?,
                ua_token: optional_str(&item, file, "uaToken")?,
                ua_brands: str_list(item.get("uaBrands"), file, "uaBrands")?,
            });
        }
        Ok(browsers)
    }

    fn load_editors(root: &Path) -> Result<Vec<Editor>> {
        let file = "registry/editors.yaml";
        let mut editors = Vec::new();
        for item in Self::load_file(root, "editors.yaml", "editors")? {
            let project_discovery = match item.get("projectDiscovery") {
                None => None,
                Some(discovery) => {
                    let kind = required_str(discovery, file, "kind")?;
                    if !DISCOVERY_KINDS.contains(&kind.as_str()) {
                        bail!(
                            "{file}: projectDiscovery.kind must be one of {}",
                            DISCOVERY_KINDS.join(", ")
                        );
                    }
                    let roots = str_list(discovery.get("roots"), file, "roots")?;
                    let products = str_list(discovery.get("products"), file, "products")?;
                    let markers = str_list(discovery.get("markers"), file, "markers")?;
                    match kind.as_str() {
                        // The state-file parsers need somewhere to look.
                        "jetbrains-xml" | "sublime-session" => {
                            if roots.is_empty() {
                                bail!("{file}: {kind} discovery needs a vendor root");
                            }
                            if kind == "jetbrains-xml" && products.is_empty() {
                                bail!("{file}: jetbrains-xml discovery needs product prefixes");
                            }
                        }
                        // Marker scans never read state files.
                        "project-markers" => {
                            if !roots.is_empty() || !products.is_empty() {
                                bail!(
                                    "{file}: project-markers discovery carries no roots/products"
                                );
                            }
                            if markers.is_empty() {
                                bail!("{file}: project-markers discovery needs markers");
                            }
                        }
                        _ => unreachable!("kind validated above"),
                    }
                    Some(ProjectDiscovery {
                        kind,
                        roots,
                        products,
                        markers,
                    })
                }
            };
            editors.push(Editor {
                id: required_str(&item, file, "id")?,
                display_name: required_str(&item, file, "displayName")?,
                aliases: str_list(item.get("aliases"), file, "aliases")?,
                bundle_id: optional_str(&item, file, "bundleId")?,
                cli_app: optional_str(&item, file, "cliApp")?,
                cli_names: str_list(item.get("cliNames"), file, "cliNames")?,
                raycast_icon: required_str(&item, file, "raycastIcon")?,
                is_default: flag(&item, file, "default")?,
                project_discovery,
            });
        }
        Ok(editors)
    }

    fn load_terminals(root: &Path) -> Result<Vec<Terminal>> {
        let file = "registry/terminals.yaml";
        let mut terminals = Vec::new();
        for item in Self::load_file(root, "terminals.yaml", "terminals")? {
            terminals.push(Terminal {
                id: required_str(&item, file, "id")?,
                display_name: required_str(&item, file, "displayName")?,
                kind: required_str(&item, file, "kind")?,
                bundle_id: optional_str(&item, file, "bundleId")?,
                focus_driver: optional_str(&item, file, "focusDriver")?,
                exe_names: str_list(item.get("exeNames"), file, "exeNames")?,
            });
        }
        Ok(terminals)
    }

    /// Structural validation (A1's guarantee: the registry references real
    /// adapters and stays unambiguous).
    fn validate(&self, root: &Path) -> Result<()> {
        let mut seen_platforms = std::collections::BTreeSet::new();
        for platform in &self.platforms {
            if !seen_platforms.insert(platform.id.as_str()) {
                bail!("duplicate platform id `{}`", platform.id);
            }
            if platform.hosts.is_empty() {
                bail!("platform `{}` declares no hosts", platform.id);
            }
            for pattern in platform
                .match_patterns
                .iter()
                .chain(platform.host_permissions.iter())
            {
                if !pattern.starts_with("https://") {
                    bail!(
                        "platform `{}`: match patterns must be https-only (ADR 0010): {pattern}",
                        platform.id
                    );
                }
            }
            if platform.raycast_only && platform.adapter.is_some() {
                bail!(
                    "platform `{}` cannot be raycast-only while carrying an adapter",
                    platform.id
                );
            }
        }
        let mut seen_browsers = std::collections::BTreeSet::new();
        let mut seen_tokens = std::collections::BTreeSet::new();
        for browser in &self.browsers {
            if !seen_browsers.insert(browser.id.as_str()) {
                bail!("duplicate browser id `{}`", browser.id);
            }
            // M46 T1: the UA hints must stay unambiguous — one token maps to
            // exactly one identity, or detection would be registry-order
            // dependent.
            if let Some(token) = &browser.ua_token
                && !seen_tokens.insert(token.as_str())
            {
                bail!("duplicate browser uaToken `{token}`");
            }
        }
        let defaults = self
            .editors
            .iter()
            .filter(|editor| editor.is_default)
            .count();
        if defaults != 1 {
            bail!("the editors registry must declare exactly one default, found {defaults}");
        }
        let mut seen_editors = std::collections::BTreeSet::new();
        for editor in &self.editors {
            if !seen_editors.insert(editor.id.as_str()) {
                bail!("duplicate editor id `{}`", editor.id);
            }
        }
        let mut seen_terminals = std::collections::BTreeSet::new();
        for terminal in &self.terminals {
            if !seen_terminals.insert(terminal.id.as_str()) {
                bail!("duplicate terminal id `{}`", terminal.id);
            }
            if terminal.kind != "emulator"
                && terminal.kind != "editor"
                && terminal.kind != "multiplexer"
            {
                bail!(
                    "terminal `{}`: kind must be `emulator`, `editor` or `multiplexer`",
                    terminal.id
                );
            }
            // M57 T1: the focus driver is the automation surface for
            // emulators and multiplexers; terminal editors are focused
            // through their hosting terminal (M64), never their own driver.
            if terminal.kind == "editor" && terminal.focus_driver.is_some() {
                bail!(
                    "terminal `{}`: terminal editors must not declare a focusDriver",
                    terminal.id
                );
            }
            if terminal.kind != "editor" {
                let Some(driver) = &terminal.focus_driver else {
                    bail!(
                        "terminal `{}`: emulators and multiplexers must declare a focusDriver",
                        terminal.id
                    );
                };
                if !FOCUS_DRIVERS.contains(&driver.as_str()) {
                    bail!(
                        "terminal `{}`: focusDriver must be one of {}",
                        terminal.id,
                        FOCUS_DRIVERS.join(", ")
                    );
                }
                if terminal.kind == "multiplexer" && terminal.bundle_id.is_some() {
                    bail!(
                        "terminal `{}`: multiplexers are CLI-driven and must not declare a bundleId",
                        terminal.id
                    );
                }
            }
        }
        // Adapter references must exist in the bundled corpus (M33).
        let adapter_dir = root.join("packages/adapters/src/adapters");
        let mut bundled = std::collections::BTreeSet::new();
        let entries = std::fs::read_dir(&adapter_dir)
            .with_context(|| format!("reading {}", adapter_dir.display()))?;
        for entry in entries {
            let path = entry?.path();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if !name.ends_with(".adapter.json") {
                continue;
            }
            let raw = std::fs::read_to_string(&path)?;
            let parsed: serde_json::Value = serde_json::from_str(&raw)?;
            if let Some(id) = parsed.get("id").and_then(serde_json::Value::as_str) {
                bundled.insert(id.to_owned());
            }
        }
        for platform in &self.platforms {
            if let Some(adapter) = &platform.adapter
                && !bundled.contains(adapter)
            {
                bail!(
                    "platform `{}` references adapter `{adapter}` without a bundled manifest",
                    platform.id
                );
            }
        }
        Ok(())
    }

    /// The host literals the A3 lint forbids outside the generated files,
    /// the registry and the declarative adapter data. GitHub stays out of
    /// the set: it is a forge identity (M73) as well as the Copilot platform
    /// host, so its release/CI URLs are functional, not recognition logic.
    fn forbidden_literals(&self) -> Vec<String> {
        let mut literals: Vec<String> = Vec::new();
        for platform in &self.platforms {
            for host in &platform.hosts {
                if host != "github.com" && !literals.contains(host) {
                    literals.push(host.clone());
                }
            }
            if let Some(ai) = &platform.ai_mode {
                for host in &ai.additional_hosts {
                    if host != "github.com" && !literals.contains(host) {
                        literals.push(host.clone());
                    }
                }
            }
        }
        literals
    }
}

fn rust_list(values: &[String]) -> String {
    if values.is_empty() {
        return "&[]".to_owned();
    }
    let items: Vec<String> = values
        .iter()
        .map(|value| format!("        {value:?},"))
        .collect();
    format!("&[\n{}\n        ]", items.join("\n"))
}

fn rust_inline_list(values: &[String]) -> String {
    let items: Vec<String> = values.iter().map(|value| format!("{value:?}")).collect();
    format!("&[{}]", items.join(", "))
}

/// M44 T1 (`docs/milestones/M44.md`): the optional per-ccTLD host
/// permission patterns — the AI Mode search surface, the declared
/// conversation paths and the `/async/` stream probe (T2) — derived from
/// the registry's own `aiMode` data so a ccTLD never grants more than its
/// AI surfaces (A2: a plain Google search stays unpermissioned).
fn ai_mode_optional_permissions(ai: &AiMode) -> Vec<String> {
    let mut out = Vec::new();
    for host in &ai.additional_hosts {
        out.push(format!("https://*.{host}{}*", ai.search_path));
        for path in &ai.paths {
            out.push(format!("https://*.{host}{path}*"));
        }
        out.push(format!("https://*.{host}/async/*"));
    }
    out
}

fn rust_module(registry: &Registry) -> String {
    let mut out = String::new();
    out.push_str(
        "// @generated by `cargo run -p xtask -- registry` from `registry/*.yaml` —\n\
         // do not edit by hand; regenerate instead. The `registry --check` CI\n\
         // step fails on drift (M35 A1).\n\
         //\n\
         // Host semantics (M0 H-044): a host matches when it equals the entry\n\
         // or is a subdomain of it, so `z.ai.evil.com` and `buzz.ai` never\n\
         // match.\n\n",
    );
    // String writes are infallible (fmt::Write on String).
    let _ = write!(
        out,
        "/// One AI-agent platform identity (M35 T1, `docs/milestones/M35.md`).\n\
         pub struct PlatformEntry {{\n\
         \x20   /// Stable registry id.\n\
         \x20   pub id: &'static str,\n\
         \x20   /// User-facing display name (notification labels included).\n\
         \x20   pub display_name: &'static str,\n\
         \x20   /// The bundled adapter id, when extension coverage exists.\n\
         \x20   pub adapter: Option<&'static str>,\n\
         \x20   /// True when only the Raycast client tracks this platform today.\n\
         \x20   pub raycast_only: bool,\n\
         \x20   /// Icon key (`brand:zai`, `builtin:Stars`).\n\
         \x20   pub raycast_icon: &'static str,\n\
         \x20   /// Product hosts (suffix matching, H-044).\n\
         \x20   pub hosts: &'static [&'static str],\n\
         \x20   /// Optional path prefixes narrowing the platform.\n\
         \x20   pub paths: &'static [&'static str],\n\
         \x20   /// Content-script match patterns.\n\
         \x20   pub match_patterns: &'static [&'static str],\n\
         \x20   /// Host-permission patterns (superset of the match patterns).\n\
         \x20   pub host_permissions: &'static [&'static str],\n\
         \x20   /// Token identifying the platform inside document titles.\n\
         \x20   pub title_token: Option<&'static str>,\n\
         \x20   /// M112 T1/A1: the document-title suffixes the platform appends\n\
         \x20   /// (`registry/platforms.yaml` `titleSuffixes`) — the notification\n\
         \x20   /// body cleanup and the TS title views strip this data-driven list;\n\
         \x20   /// vendor suffix lists never live in code (A1).\n\
         \x20   pub title_suffixes: &'static [&'static str],\n\
         \x20   /// AI Mode classification rules when the platform is Google AI.\n\
         \x20   pub ai_mode: Option<AiModeEntry>,\n\
         }}\n\n"
    );
    // String writes are infallible (fmt::Write on String).
    let _ = write!(
        out,
        "/// AI Mode deep-link rules (`/ai` paths or the search `udm=50` param).\n\
         pub struct AiModeEntry {{\n\
         \x20   /// Extra product hosts covered by AI Mode (ccTLD variants).\n\
         \x20   pub additional_hosts: &'static [&'static str],\n\
         \x20   /// Optional per-ccTLD host permissions (M44 T1): the search\n\
         \x20   /// surface, the conversation paths and the `/async/` stream probe.\n\
         \x20   pub optional_permissions: &'static [&'static str],\n\
         \x20   /// Conversation path prefixes.\n\
         \x20   pub paths: &'static [&'static str],\n\
         \x20   /// The search path that hosts the AI Mode deep link.\n\
         \x20   pub search_path: &'static str,\n\
         \x20   /// The deep-link query parameter.\n\
         \x20   pub deep_link_param: &'static str,\n\
         }}\n\n"
    );
    // String writes are infallible (fmt::Write on String).
    let _ = write!(
        out,
        "/// One browser identity (M35 T1; M46 T1/T3 adds the activation and\n\
         /// user-agent hints).\n\
         pub struct BrowserEntry {{\n\
         \x20   /// Stable registry id.\n\
         \x20   pub id: &'static str,\n\
         \x20   /// User-facing display name.\n\
         \x20   pub display_name: &'static str,\n\
         \x20   /// Icon key (`brand:chrome`, `builtin:Globe`).\n\
         \x20   pub raycast_icon: &'static str,\n\
         \x20   /// macOS bundle identifier for `activate_browser_app` (M46 T3).\n\
         \x20   pub bundle_id: Option<&'static str>,\n\
         \x20   /// Case-sensitive `navigator.userAgent` substring (M46 T1).\n\
         \x20   pub ua_token: Option<&'static str>,\n\
         \x20   /// `navigator.userAgentData.brands` brand names.\n\
         \x20   pub ua_brands: &'static [&'static str],\n\
         }}\n\n"
    );
    // String writes are infallible (fmt::Write on String).
    let _ = write!(
        out,
        "/// One editor identity (M35 T1; consumed by `editor.rs` and Raycast).\n\
         pub struct EditorEntry {{\n\
         \x20   /// Stable registry id.\n\
         \x20   pub id: &'static str,\n\
         \x20   /// User-facing display name.\n\
         \x20   pub display_name: &'static str,\n\
         \x20   /// Lower-case aliases accepted by the `editor.favorite` setting.\n\
         \x20   pub aliases: &'static [&'static str],\n\
         \x20   /// macOS bundle identifier for window discovery.\n\
         \x20   pub bundle_id: Option<&'static str>,\n\
         \x20   /// CLI launch name.\n\
         \x20   pub cli_app: Option<&'static str>,\n\
         \x20   /// CLI probe names of the registry-driven open path (M59 T1).\n\
         \x20   pub cli_names: &'static [&'static str],\n\
         \x20   /// Icon key.\n\
         \x20   pub raycast_icon: &'static str,\n\
         \x20   /// The single fallback entry for unknown favorites.\n\
         \x20   pub is_default: bool,\n\
         \x20   /// M63 open-project discovery recipe; `None` for the VS Code\n\
         \x20   /// family (the M62 `storage.json` seam).\n\
         \x20   pub project_discovery: Option<ProjectDiscoveryEntry>,\n\
         }}\n\n"
    );
    // String writes are infallible (fmt::Write on String).
    let _ = write!(
        out,
        "/// The M63 open-project discovery recipe (`registry/editors.yaml`\n\
         /// `projectDiscovery`), consumed by `project_files.rs`.\n\
         pub struct ProjectDiscoveryEntry {{\n\
         \x20   /// `jetbrains-xml`, `sublime-session` or `project-markers`.\n\
         \x20   pub kind: &'static str,\n\
         \x20   /// Vendor directories under `~/Library/Application Support`\n\
         \x20   /// (macOS layout) and `~/.config` (XDG layout).\n\
         \x20   pub roots: &'static [&'static str],\n\
         \x20   /// Product-directory prefixes (`IntelliJIdea2024.2` starts with\n\
         \x20   /// `IntelliJIdea`); `jetbrains-xml` only.\n\
         \x20   pub products: &'static [&'static str],\n\
         \x20   /// Repo-local markers: a leading `*.` marks a suffix glob\n\
         \x20   /// (`*.xcodeproj`), anything else a literal directory name\n\
         \x20   /// (`.nova`); `project-markers` only.\n\
         \x20   pub markers: &'static [&'static str],\n\
         }}\n\n"
    );
    // String writes are infallible (fmt::Write on String).
    let _ = write!(
        out,
        "/// One terminal identity (M35 T1; the M57/M64 seam).\n\
         pub struct TerminalEntry {{\n\
         \x20   /// Stable registry id.\n\
         \x20   pub id: &'static str,\n\
         \x20   /// User-facing display name.\n\
         \x20   pub display_name: &'static str,\n\
         \x20   /// `emulator`, `editor` or `multiplexer`.\n\
         \x20   pub kind: &'static str,\n\
         \x20   /// macOS bundle identifier, when the terminal is an app.\n\
         \x20   pub bundle_id: Option<&'static str>,\n\
         \x20   /// Executable basenames for terminal-based editors.\n\
         \x20   pub exe_names: &'static [&'static str],\n\
         \x20   /// M57 focus driver id (`applescript-tty`, `remote-control`,\n\
         \x20   /// `cli`, `title-ax`, `none`); `None` for terminal editors.\n\
         \x20   pub focus_driver: Option<&'static str>,\n\
         }}\n\n"
    );

    out.push_str("/// The AI-agent platforms, in registry declaration order (M35 T1).\n");
    out.push_str("pub const PLATFORMS: &[PlatformEntry] = &[\n");
    for platform in &registry.platforms {
        let ai_mode = match &platform.ai_mode {
            None => "None".to_owned(),
            Some(ai) => format!(
                "Some(AiModeEntry {{ additional_hosts: {}, optional_permissions: {}, paths: {}, search_path: {:?}, deep_link_param: {:?} }})",
                rust_inline_list(&ai.additional_hosts),
                rust_inline_list(&ai_mode_optional_permissions(ai)),
                rust_inline_list(&ai.paths),
                ai.search_path,
                ai.deep_link_param,
            ),
        };
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = write!(
            out,
            "    PlatformEntry {{\n\
             \x20       id: {:?},\n\
             \x20       display_name: {:?},\n\
             \x20       adapter: {},\n\
             \x20       raycast_only: {},\n\
             \x20       raycast_icon: {:?},\n\
             \x20       hosts: {},\n\
             \x20       paths: {},\n\
             \x20       match_patterns: {},\n\
             \x20       host_permissions: {},\n\
             \x20       title_token: {},\n\
             \x20       title_suffixes: {},\n\
             \x20       ai_mode: {},\n\
             \x20   }},\n",
            platform.id,
            platform.display_name,
            rust_option(platform.adapter.as_ref()),
            platform.raycast_only,
            platform.raycast_icon,
            rust_list(&platform.hosts),
            rust_inline_list(&platform.paths),
            rust_list(&platform.match_patterns),
            rust_list(&platform.host_permissions),
            rust_option(platform.title_token.as_ref()),
            rust_inline_list(&platform.title_suffixes),
            ai_mode,
        );
    }
    out.push_str("];\n\n");

    out.push_str("/// The browser identities, in registry declaration order (M35 T1).\n");
    out.push_str("pub const BROWSERS: &[BrowserEntry] = &[\n");
    for browser in &registry.browsers {
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = writeln!(
            out,
            "    BrowserEntry {{\n\
             \x20       id: {:?},\n\
             \x20       display_name: {:?},\n\
             \x20       raycast_icon: {:?},\n\
             \x20       bundle_id: {},\n\
             \x20       ua_token: {},\n\
             \x20       ua_brands: {},\n\
             \x20   }},",
            browser.id,
            browser.display_name,
            browser.raycast_icon,
            rust_option(browser.bundle_id.as_ref()),
            rust_option(browser.ua_token.as_ref()),
            rust_inline_list(&browser.ua_brands),
        );
    }
    out.push_str("];\n\n");

    out.push_str("/// The editor identities, in registry declaration order (M35 T1).\n");
    out.push_str("pub const EDITORS: &[EditorEntry] = &[\n");
    for editor in &registry.editors {
        let discovery = match &editor.project_discovery {
            None => "None".to_owned(),
            Some(plan) => format!(
                "Some(ProjectDiscoveryEntry {{ kind: {:?}, roots: {}, products: {}, markers: {} }})",
                plan.kind,
                rust_inline_list(&plan.roots),
                rust_inline_list(&plan.products),
                rust_inline_list(&plan.markers),
            ),
        };
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = write!(
            out,
            "    EditorEntry {{\n\
             \x20       id: {:?},\n\
             \x20       display_name: {:?},\n\
             \x20       aliases: {},\n\
             \x20       bundle_id: {},\n\
             \x20       cli_app: {},\n\
             \x20       cli_names: {},\n\
             \x20       raycast_icon: {:?},\n\
             \x20       is_default: {},\n\
             \x20       project_discovery: {},\n\
             \x20   }},\n",
            editor.id,
            editor.display_name,
            rust_inline_list(&editor.aliases),
            rust_option(editor.bundle_id.as_ref()),
            rust_option(editor.cli_app.as_ref()),
            rust_inline_list(&editor.cli_names),
            editor.raycast_icon,
            editor.is_default,
            discovery,
        );
    }
    out.push_str("];\n\n");

    out.push_str("/// The terminal identities, in registry declaration order (M35 T1).\n");
    out.push_str("pub const TERMINALS: &[TerminalEntry] = &[\n");
    for terminal in &registry.terminals {
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = write!(
            out,
            "    TerminalEntry {{\n\
             \x20       id: {:?},\n\
             \x20       display_name: {:?},\n\
             \x20       kind: {:?},\n\
             \x20       bundle_id: {},\n\
             \x20       exe_names: {},\n\
             \x20       focus_driver: {},\n\
             \x20   }},\n",
            terminal.id,
            terminal.display_name,
            terminal.kind,
            rust_option(terminal.bundle_id.as_ref()),
            rust_inline_list(&terminal.exe_names),
            rust_option(terminal.focus_driver.as_ref()),
        );
    }
    out.push_str("];\n");
    out
}

/// Formats emitted Rust through `rustfmt` so the generated file is always
/// canonical (`cargo fmt --all --check` and `registry --check` agree).
/// Falls back to the raw emission when `rustfmt` is unavailable.
fn rustfmt_pass(code: &str) -> String {
    use std::io::Write as _;
    use std::process::Stdio;
    let Ok(mut child) = std::process::Command::new("rustfmt")
        .arg("--edition=2024")
        .arg("--emit=stdout")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return code.to_owned();
    };
    if let Some(stdin) = child.stdin.as_mut()
        && stdin.write_all(code.as_bytes()).is_err()
    {
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = child.kill();
        return code.to_owned();
    }
    match child.wait_with_output() {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).into_owned()
        }
        _ => code.to_owned(),
    }
}

fn rust_option(value: Option<&String>) -> String {
    match value {
        Some(value) => format!("Some({value:?})"),
        None => "None".to_owned(),
    }
}

/// The shared TypeScript tail: pure matchers both generated files carry.
fn ts_matcher_helpers() -> String {
    String::from(
        "function urlMatchesPattern(pattern: string, url: URL): boolean {\n\
         \x20 const schemeSeparator = pattern.indexOf('://');\n\
         \x20 const scheme = pattern.slice(0, schemeSeparator);\n\
         \x20 const rest = pattern.slice(schemeSeparator + 3);\n\
         \x20 const slash = rest.indexOf('/');\n\
         \x20 const hostPart = slash >= 0 ? rest.slice(0, slash) : rest;\n\
         \x20 const pathPart = slash >= 0 ? rest.slice(slash) : '/';\n\
         \x20 if (url.protocol !== `${scheme}:`) return false;\n\
         \x20 const wildcard = hostPart.startsWith('*.');\n\
         \x20 const host = wildcard ? hostPart.slice(2) : hostPart;\n\
         \x20 const hostMatches = wildcard\n\
         \x20   ? url.hostname === host || url.hostname.endsWith(`.${host}`)\n\
         \x20   : url.hostname === host;\n\
         \x20 if (!hostMatches) return false;\n\
         \x20 const escaped = pathPart.replace(/[.*+?^${}()|[\\]\\\\]/g, String.fromCharCode(92) + '$&');\n\
         \x20 return new RegExp(`^${escaped.replace(/\\\\\\*/g, '.*')}$`).test(url.pathname || '/');\n\
         }\n\n\
         /** H-044 exact-host semantics: the domain itself or a true subdomain. */\n\
         export function hostMatchesDomain(host: string, domain: string): boolean {\n\
         \x20 return host === domain || host.endsWith(`.${domain}`);\n\
         }\n\n\
         /**\n\
          * The registry-driven platform lookup (M35 T3): match patterns first\n\
          * (path-aware), then host + optional path prefixes.\n\
          */\n\
         export function platformForUrl(rawUrl: string): PlatformInfo | null {\n\
         \x20 let parsed: URL;\n\
         \x20 try {\n\
         \x20   parsed = new URL(rawUrl);\n\
         \x20 } catch {\n\
         \x20   return null;\n\
         \x20 }\n\
         \x20 if (parsed.protocol !== 'https:') return null;\n\
         \x20 for (const platform of PLATFORMS) {\n\
         \x20   if (platform.matchPatterns.length > 0) {\n\
         \x20     if (platform.matchPatterns.some((pattern) => urlMatchesPattern(pattern, parsed))) {\n\
         \x20       return platform;\n\
         \x20     }\n\
         \x20     continue;\n\
         \x20   }\n\
         \x20   const hostOk = platform.hosts.some((domain) => hostMatchesDomain(parsed.hostname, domain));\n\
         \x20   const pathOk =\n\
         \x20     platform.paths.length === 0 ||\n\
         \x20     platform.paths.some((prefix) => parsed.pathname.startsWith(prefix));\n\
         \x20   if (hostOk && pathOk) return platform;\n\
         \x20 }\n\
         \x20 return null;\n\
         }\n",
    )
}

fn extension_ts_module(registry: &Registry) -> String {
    let mut out = String::new();
    out.push_str(
        "/**\n\
         * @generated by `cargo run -p xtask -- registry` from `registry/*.yaml` —\n\
         * do not edit by hand; regenerate instead (`registry --check` gates\n\
         * drift, M35 A1).\n\
         */\n\n\
         export interface PlatformInfo {\n\
         \x20 id: string;\n\
         \x20 displayName: string;\n\
         \x20 adapterId?: string;\n\
         \x20 raycastOnly: boolean;\n\
         \x20 hosts: string[];\n\
         \x20 paths: string[];\n\
         \x20 matchPatterns: string[];\n\
         \x20 hostPermissions: string[];\n\
         \x20 hostPermissionsOptional: boolean;\n\
         \x20 titleToken?: string;\n\
         \x20 /** M112 T1/A1: the document-title suffixes the platform appends;\n\
         \x20  * title views strip this generated list — never a literal list. */\n\
         \x20 titleSuffixes: string[];\n\
         \x20 iconKey: string;\n\
         \x20 aiMode?: { additionalHosts: string[]; optionalPermissions: string[]; paths: string[]; searchPath: string; deepLinkParam: string };\n\
         }\n\n\
         export interface BrowserInfo {\n\
         \x20 id: string;\n\
         \x20 displayName: string;\n\
         \x20 iconKey: string;\n\
         \x20 bundleId?: string;\n\
         \x20 uaToken?: string;\n\
         \x20 uaBrands: string[];\n\
         }\n\n\
         export interface EditorInfo {\n\
         \x20 id: string;\n\
         \x20 displayName: string;\n\
         \x20 aliases: string[];\n\
         \x20 bundleId?: string;\n\
         \x20 cliApp?: string;\n\
         \x20 cliNames?: string[];\n\
         \x20 iconKey: string;\n\
         \x20 isDefault: boolean;\n\
         \x20 projectDiscovery?: { kind: string; roots: string[]; products: string[]; markers: string[] };\n\
         }\n\n\
         export interface TerminalInfo {\n\
         \x20 id: string;\n\
         \x20 displayName: string;\n\
         \x20 kind: 'emulator' | 'editor' | 'multiplexer';\n\
         \x20 bundleId?: string;\n\
         \x20 exeNames: string[];\n\
         }\n\n",
    );
    out.push('\n');
    push_platforms_ts(&mut out, registry);
    push_browsers_editors_terminals_ts(&mut out, registry);
    // String writes are infallible (fmt::Write on String).
    let _ = write!(
        out,
        "\n/** Content-script match patterns (M35 T2; replaces origins.ts\n\
                  * tables). Platforms whose host permissions are optional (M41 T2/A3,\n\
                  * INV-09) inject only after the user grants them, so they stay out\n\
                  * of the install-time manifest. */\n\n\
                  export const AI_MATCH_PATTERNS: string[] = PLATFORMS.flatMap(\n\
                  \x20 (platform) => (platform.hostPermissionsOptional ? [] : platform.matchPatterns),\n\
                  );\n\n\
                  /** Host permissions (M35 T2): a superset of the match patterns;\n\
                  * optional-permission platforms (M41 wave 1) stay out (A3). */\n\n\
                  export const AI_HOST_PERMISSIONS: string[] = PLATFORMS.flatMap(\n\
                  \x20 (platform) => (platform.hostPermissionsOptional ? [] : platform.hostPermissions),\n\
                  );\n\n\
                  /** Optional host permissions (M44 T1, `docs/milestones/M44.md`):\n\
                  * the per-ccTLD AI Mode surfaces plus the M41 wave-1 platforms\n\
                  * (`claude`, `chatgpt`) — requested only when the user enables the\n\
                  * platform, never at install time. */\n\n\
                  export const AI_OPTIONAL_HOST_PERMISSIONS: string[] = PLATFORMS.flatMap(\n\
                  \x20 (platform) =>\n\
                  \x20   platform.hostPermissionsOptional\n\
                  \x20     ? platform.hostPermissions\n\
                  \x20     : (platform.aiMode?.optionalPermissions ?? []),\n\
                  );\n\n\
                  /** The match patterns of the optional-permission platforms (M41 T2).\n\
                  * The e2e feature-flagged manifest folds them back into the required\n\
                  * lists via `cargo run -p xtask -- registry --optional-in-required`. */\n\n\
                  export const AI_OPTIONAL_MATCH_PATTERNS: string[] = PLATFORMS.flatMap(\n\
                  \x20 (platform) => (platform.hostPermissionsOptional ? platform.matchPatterns : []),\n\
                  );\n"
    );

    out.push_str(&ts_matcher_helpers());
    // String writes are infallible (fmt::Write on String).
    let _ = write!(
        out,
        "\n/**\n\
         * The background probe gate (M35 T3): extension-covered platforms\n\
         * only — Raycast-only identities are not probe targets.\n\
         */\n\
         export function isSupportedAiUrl(rawUrl?: string): boolean {{\n\
         \x20 if (!rawUrl) return false;\n\
         \x20 let parsed: URL;\n\
         \x20 try {{\n\
         \x20   parsed = new URL(rawUrl);\n\
         \x20 }} catch {{\n\
         \x20   return false;\n\
         \x20 }}\n\
         \x20 return PLATFORMS.some(\n\
         \x20   (platform) =>\n\
         \x20     !platform.raycastOnly && platform.matchPatterns.some((pattern) => urlMatchesPattern(pattern, parsed)),\n\
         \x20 );\n\
         }}\n"
    );
    out
}

fn raycast_ts_module(registry: &Registry) -> String {
    let mut out = String::new();
    out.push_str(
        "/**\n\
         * @generated by `cargo run -p xtask -- registry` from `registry/*.yaml` —\n\
         * do not edit by hand; regenerate instead (`registry --check` gates\n\
         * drift, M35 A1).\n\
         */\n\n\
         export interface PlatformInfo {\n\
         \x20 id: string;\n\
         \x20 displayName: string;\n\
         \x20 adapterId?: string;\n\
         \x20 raycastOnly: boolean;\n\
         \x20 hosts: string[];\n\
         \x20 paths: string[];\n\
         \x20 matchPatterns: string[];\n\
         \x20 hostPermissions: string[];\n\
         \x20 hostPermissionsOptional: boolean;\n\
         \x20 titleToken?: string;\n\
         \x20 /** M112 T1/A1: the document-title suffixes the platform appends;\n\
         \x20  * title views strip this generated list — never a literal list. */\n\
         \x20 titleSuffixes: string[];\n\
         \x20 iconKey: string;\n\
         \x20 aiMode?: { additionalHosts: string[]; optionalPermissions: string[]; paths: string[]; searchPath: string; deepLinkParam: string };\n\
         }\n\n\
         export interface BrowserInfo {\n\
         \x20 id: string;\n\
         \x20 displayName: string;\n\
         \x20 iconKey: string;\n\
         \x20 bundleId?: string;\n\
         \x20 uaToken?: string;\n\
         \x20 uaBrands: string[];\n\
         }\n\n\
         export interface EditorInfo {\n\
         \x20 id: string;\n\
         \x20 displayName: string;\n\
         \x20 aliases: string[];\n\
         \x20 bundleId?: string;\n\
         \x20 cliApp?: string;\n\
         \x20 cliNames?: string[];\n\
         \x20 iconKey: string;\n\
         \x20 isDefault: boolean;\n\
         \x20 projectDiscovery?: { kind: string; roots: string[]; products: string[]; markers: string[] };\n\
         }\n\n\
         export interface TerminalInfo {\n\
         \x20 id: string;\n\
         \x20 displayName: string;\n\
         \x20 kind: 'emulator' | 'editor' | 'multiplexer';\n\
         \x20 bundleId?: string;\n\
         \x20 exeNames: string[];\n\
         }\n\n",
    );
    out.push('\n');
    push_platforms_ts(&mut out, registry);
    push_browsers_editors_terminals_ts(&mut out, registry);
    out.push('\n');
    out.push_str(&ts_matcher_helpers());
    out
}

fn push_platforms_ts(out: &mut String, registry: &Registry) {
    writeln!(out, "export const PLATFORMS: PlatformInfo[] = [").ok();
    for platform in &registry.platforms {
        let adapter = match platform.adapter.as_ref() {
            Some(value) => format!("adapterId: {value:?},"),
            None => String::new(),
        };
        let ai_mode = match platform.ai_mode.as_ref() {
            Some(ai) => format!(
                "aiMode: {{ additionalHosts: [{}], optionalPermissions: [{}], paths: [{}], searchPath: {:?}, deepLinkParam: {:?} }},",
                ai.additional_hosts
                    .iter()
                    .map(|host| format!("{host:?}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                ai_mode_optional_permissions(ai)
                    .iter()
                    .map(|pattern| format!("{pattern:?}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                ai.paths
                    .iter()
                    .map(|path| format!("{path:?}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                ai.search_path,
                ai.deep_link_param,
            ),
            None => String::new(),
        };
        let hosts = platform
            .hosts
            .iter()
            .map(|host| format!("{host:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let paths = platform
            .paths
            .iter()
            .map(|path| format!("{path:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let match_patterns = platform
            .match_patterns
            .iter()
            .map(|pattern| format!("{pattern:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let host_permissions = platform
            .host_permissions
            .iter()
            .map(|pattern| format!("{pattern:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let title_token = match platform.title_token.as_ref() {
            Some(value) => format!("titleToken: {value:?},"),
            None => String::new(),
        };
        let title_suffixes = platform
            .title_suffixes
            .iter()
            .map(|suffix| format!("{suffix:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = write!(
            out,
            "  {{\n\
             \x20   id: {:?},\n\
             \x20   displayName: {:?},\n\
             \x20   {adapter}\n\
             \x20   raycastOnly: {},\n\
             \x20   iconKey: {:?},\n\
             \x20   hosts: [{}],\n\
             \x20   paths: [{}],\n\
             \x20   matchPatterns: [{}],\n\
             \x20   hostPermissions: [{}],\n\
             \x20   hostPermissionsOptional: {},\n\
             \x20   {title_token}\n\
             \x20   titleSuffixes: [{title_suffixes}],\n\
             \x20   {ai_mode}\n\
             \x20 }},\n",
            platform.id,
            platform.display_name,
            platform.raycast_only,
            platform.raycast_icon,
            hosts,
            paths,
            match_patterns,
            host_permissions,
            platform.host_permissions_optional,
        );
    }
    out.push_str("];\n\n");
}

fn push_browsers_editors_terminals_ts(out: &mut String, registry: &Registry) {
    // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
    let _ = writeln!(out, "export const BROWSERS: BrowserInfo[] = [");
    for browser in &registry.browsers {
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = write!(
            out,
            "  {{ id: {:?}, displayName: {:?}, iconKey: {:?}, uaBrands: [{}], ",
            browser.id,
            browser.display_name,
            browser.raycast_icon,
            browser
                .ua_brands
                .iter()
                .map(|brand| format!("{brand:?}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        if let Some(bundle) = &browser.bundle_id {
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            let _ = write!(out, "bundleId: {bundle:?}, ");
        }
        if let Some(token) = &browser.ua_token {
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            let _ = write!(out, "uaToken: {token:?}, ");
        }
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = writeln!(out, "}},");
    }
    out.push_str("];\n\n");

    // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
    let _ = writeln!(out, "export const EDITORS: EditorInfo[] = [");
    for editor in &registry.editors {
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = write!(
            out,
            "  {{ id: {:?}, displayName: {:?}, aliases: [{}], ",
            editor.id,
            editor.display_name,
            editor
                .aliases
                .iter()
                .map(|alias| format!("{alias:?}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        if let Some(bundle) = &editor.bundle_id {
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            let _ = write!(out, "bundleId: {bundle:?}, ");
        }
        if let Some(cli) = &editor.cli_app {
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            let _ = write!(out, "cliApp: {cli:?}, ");
        }
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = write!(
            out,
            "iconKey: {:?}, isDefault: {}, ",
            editor.raycast_icon, editor.is_default,
        );
        if let Some(plan) = &editor.project_discovery {
            let list = |values: &[String]| {
                values
                    .iter()
                    .map(|value| format!("{value:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            let _ = write!(
                out,
                "projectDiscovery: {{ kind: {:?}, roots: [{}], products: [{}], markers: [{}] }}, ",
                plan.kind,
                list(&plan.roots),
                list(&plan.products),
                list(&plan.markers),
            );
        }
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = writeln!(out, "}},");
    }
    out.push_str("];\n\n");

    // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
    let _ = writeln!(out, "export const TERMINALS: TerminalInfo[] = [");
    for terminal in &registry.terminals {
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = write!(
            out,
            "  {{ id: {:?}, displayName: {:?}, kind: {:?}, ",
            terminal.id, terminal.display_name, terminal.kind,
        );
        if let Some(bundle) = &terminal.bundle_id {
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            let _ = write!(out, "bundleId: {bundle:?}, ");
        }
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = writeln!(
            out,
            "exeNames: [{}] }},",
            terminal
                .exe_names
                .iter()
                .map(|name| format!("{name:?}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    out.push_str("];\n");
}

fn readme_block(registry: &Registry) -> String {
    let extension = dedupe_display_names(
        registry
            .platforms
            .iter()
            .filter(|platform| !platform.raycast_only),
    );
    let raycast = dedupe_display_names(registry.platforms.iter());
    format!(
        "Supported agent platforms (M35 registry): extension-tracked — {}. Raycast also tracks {}.\n",
        extension.join(", "),
        raycast.join(", "),
    )
}

/// Display names in declaration order, deduplicated (the google-fr variant
/// shares the Google AI label).
fn dedupe_display_names<'entry, I: Iterator<Item = &'entry Platform>>(platforms: I) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for platform in platforms {
        if !names.contains(&platform.display_name) {
            names.push(platform.display_name.clone());
        }
    }
    names
}

fn store_listing_block(registry: &Registry) -> String {
    let extension = dedupe_display_names(
        registry
            .platforms
            .iter()
            .filter(|platform| !platform.raycast_only),
    );
    let raycast = dedupe_display_names(registry.platforms.iter());
    format!(
        "supportedAgentPlatforms:\n  extension: [{extension}]\n  raycast: [{raycast}]\n",
        extension = extension.join(", "),
        raycast = raycast.join(", "),
    )
}

/// Replaces the content between two markers; errors when a marker is
/// missing (the checked-in files carry empty marker blocks).
fn replace_between_markers(path: &Path, begin: &str, end: &str, content: &str) -> Result<String> {
    let raw =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let begin_pos = raw
        .find(begin)
        .with_context(|| format!("{}: missing begin marker", path.display()))?;
    let start = begin_pos + begin.len();
    let end_pos = raw[start..]
        .find(end)
        .with_context(|| format!("{}: missing end marker", path.display()))?
        + start;
    // Idempotent layout: the generated content sits on its own line(s)
    // between the markers, so write-time and check-time renders agree.
    let updated = format!(
        "{}\n{}\n{}{}",
        &raw[..start],
        content.trim_end(),
        end,
        &raw[end_pos + end.len()..],
    );
    Ok(updated)
}
/// A3 lint: no registry host literal outside the registry, the generated
/// files, the declarative adapters and the exempted test/comment context.
fn host_literal_violations(root: &Path, literals: &[String]) -> Vec<String> {
    let mut violations = Vec::new();
    for relative in A3_SCAN_PATHS {
        let path = root.join(relative);
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (index, line) in raw.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") || trimmed.starts_with('*') {
                continue;
            }
            if in_test_module(&raw, index) {
                continue;
            }
            for literal in literals {
                if line.contains(literal.as_str()) {
                    violations.push(format!("{relative}:{}: {literal}", index + 1));
                }
            }
        }
    }
    violations
}

/// Whether the 0-based line sits inside a `#[cfg(test)] mod … { … }` block
/// (brace-depth tracking from the `#[cfg(test)]` line).
fn in_test_module(raw: &str, line_index: usize) -> bool {
    let mut depth: i64 = 0;
    let mut test_depth: Option<i64> = None;
    for (index, line) in raw.lines().enumerate() {
        if index == line_index {
            return test_depth.is_some();
        }
        let trimmed = line.trim();
        if test_depth.is_none() && trimmed == "#[cfg(test)]" {
            test_depth = Some(depth);
            continue;
        }
        let opens = line.matches('{').count();
        let closes = line.matches('}').count();
        depth +=
            i64::try_from(opens).unwrap_or(i64::MAX) - i64::try_from(closes).unwrap_or(i64::MAX);
        if let Some(marker) = test_depth
            && depth <= marker
            && opens + closes > 0
        {
            test_depth = None;
        }
    }
    false
}

/// Writes (or verifies) every generated artifact.
///
/// # Errors
///
/// Returns an error when a registry file is malformed, a generated file
/// drifted in `--check` mode, or a host literal escaped the registry (A3).
pub fn run(args: &[String]) -> Result<()> {
    let check = args.iter().any(|argument| argument == "--check");
    let root = crate::repo_root();
    let registry = Registry::load(&root)?;
    registry.validate(&root)?;

    let mut outputs: Vec<(PathBuf, String)> = Vec::new();
    outputs.push((
        root.join("crates/braid-platform/src/platform_registry.gen.rs"),
        rustfmt_pass(&rust_module(&registry)),
    ));
    outputs.push((
        root.join("packages/extension/src/core/registry.gen.ts"),
        extension_ts_module(&registry),
    ));
    outputs.push((
        root.join("packages/raycast/src/registry.gen.ts"),
        raycast_ts_module(&registry),
    ));

    let readme = replace_between_markers(
        &root.join("README.md"),
        README_MARKER_BEGIN,
        README_MARKER_END,
        &readme_block(&registry),
    )?;
    outputs.push((root.join("README.md"), readme));
    let store = replace_between_markers(
        &root.join("store-listing.yml"),
        STORE_MARKER_BEGIN,
        STORE_MARKER_END,
        &store_listing_block(&registry),
    )?;
    outputs.push((root.join("store-listing.yml"), store));

    if check {
        for (path, expected) in &outputs {
            let current = std::fs::read_to_string(path).unwrap_or_default();
            if &current != expected {
                bail!(
                    "registry codegen drift in {} — run `cargo run -p xtask -- registry` (M35 A1)",
                    path.display()
                );
            }
        }
        let violations = host_literal_violations(&root, &registry.forbidden_literals());
        if !violations.is_empty() {
            bail!(
                "platform host literals outside the registry/generated files (M35 A3):\n  {}",
                violations.join("\n  ")
            );
        }
        println!("registry --check: 4 artifacts fresh, A3 lint clean");
        return Ok(());
    }

    for (path, content) in &outputs {
        std::fs::write(path, content).with_context(|| format!("writing {}", path.display()))?;
    }
    println!(
        "registry codegen: {} artifacts written (Rust tables, extension + Raycast TS, README, store listing)",
        outputs.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{in_test_module, replace_between_markers};

    #[test]
    fn markers_replace_content() {
        let dir = std::env::temp_dir().join("xtask-registry-markers");
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("block.txt");
        std::fs::write(&path, "a\nBEGIN\nold\nEND\nb\n")
            .map_err(|err| err.to_string())
            .ok();
        let updated = replace_between_markers(&path, "BEGIN", "END", "new\n");
        assert!(updated.is_ok());
        assert_eq!(updated.unwrap_or_default(), "a\nBEGIN\nnew\nEND\nb\n");
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = std::fs::remove_file(&path); // best-effort test cleanup: a leftover file changes nothing.
    }

    #[test]
    fn test_module_detection_is_brace_scoped() {
        let raw = "fn a() {}\n#[cfg(test)]\nmod t {\n    const URL: &str = \"https://z.ai\";\n}\nfn b() -> &'static str { \"https://z.ai\" }\n";
        assert!(in_test_module(raw, 3));
        assert!(!in_test_module(raw, 5));
    }
}
