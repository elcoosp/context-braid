//! The M71 workspace groups (`docs/milestones/M71.md`): users group repos
//! into projects ("frontend", "backend", "infra"), tag, favorite and alias
//! them, and treat a project as the unit of attention.
//!
//! > **T1.** Data model: project {name, repos[], color, icon, aliases[]};
//! > auto-suggest groups from monorepo structure, org names and co-edit
//! > patterns.
//! > **T3.** Matching: a tab may bind to a project and resolve to a
//! > primary repo with alternates.
//! > **T4.** Persist and sync via the store; include in export.
//!
//! Pure data + policy: the daemon owns persistence (the M12/M13 store)
//! and feeds the directory into the matching engine as the declared-alias
//! channel. Nothing here touches the network.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Hard cap for the project directory (INV-13: bounded user data).
pub const PROJECTS_CAP: usize = 256;
/// Hard cap for one group's member repos (INV-13).
pub const GROUP_MEMBER_CAP: usize = 64;
/// Hard cap for one group's aliases (INV-13).
pub const GROUP_ALIAS_CAP: usize = 16;
/// Minimum co-edit weight for the suggester's co-edit rule (T1).
pub const CO_EDIT_MIN_WEIGHT: u32 = 3;

/// Why a project group was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectError {
    /// The name is empty or whitespace.
    EmptyName,
    /// A group with no member repos is not a group.
    NoMembers,
    /// More member repos than [`GROUP_MEMBER_CAP`].
    TooManyMembers,
    /// More aliases than [`GROUP_ALIAS_CAP`].
    TooManyAliases,
    /// The directory already holds [`PROJECTS_CAP`] groups.
    DirectoryFull,
}

impl std::fmt::Display for ProjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => write!(f, "project name must not be empty"),
            Self::NoMembers => write!(f, "a project needs at least one repository"),
            Self::TooManyMembers => {
                write!(f, "a project holds at most {GROUP_MEMBER_CAP} repositories")
            }
            Self::TooManyAliases => {
                write!(f, "a project carries at most {GROUP_ALIAS_CAP} aliases")
            }
            Self::DirectoryFull => {
                write!(
                    f,
                    "the project directory holds at most {PROJECTS_CAP} projects"
                )
            }
        }
    }
}

impl std::error::Error for ProjectError {}

/// One user-defined project group (T1): a named set of member repos with
/// display hints and declared aliases. Members and aliases are stored
/// sorted and deduplicated so ordering is deterministic everywhere (A2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectGroup {
    /// The display name (non-empty, trimmed).
    pub name: String,
    /// The member repository names, sorted.
    pub repos: Vec<String>,
    /// An optional display color hint (empty when unset).
    #[serde(default)]
    pub color: String,
    /// An optional display icon hint (empty when unset).
    #[serde(default)]
    pub icon: String,
    /// Declared aliases the matcher recognizes for every member (T3),
    /// lowercased and sorted.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Whether the project is a favorite (T2: favorites pin to the top).
    #[serde(default)]
    pub favorite: bool,
    /// When the group last changed (epoch ms).
    pub updated_ms: u64,
}

impl ProjectGroup {
    /// Validates and builds one group (T1): trims the name, sorts and
    /// deduplicates members and aliases.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError`] when the name is empty, there are no
    /// members, or a cap is exceeded (INV-13).
    pub fn new(
        name: &str,
        repos: Vec<String>,
        color: &str,
        icon: &str,
        aliases: Vec<String>,
        favorite: bool,
        updated_ms: u64,
    ) -> Result<Self, ProjectError> {
        if name.trim().is_empty() {
            return Err(ProjectError::EmptyName);
        }
        if repos.is_empty() {
            return Err(ProjectError::NoMembers);
        }
        if repos.len() > GROUP_MEMBER_CAP {
            return Err(ProjectError::TooManyMembers);
        }
        if aliases.len() > GROUP_ALIAS_CAP {
            return Err(ProjectError::TooManyAliases);
        }
        let mut repos: Vec<String> = repos;
        repos.sort();
        repos.dedup();
        let mut aliases: Vec<String> = aliases
            .into_iter()
            .map(|alias| alias.trim().to_lowercase())
            .filter(|alias| !alias.is_empty())
            .collect();
        aliases.sort();
        aliases.dedup();
        Ok(Self {
            name: name.to_string(),
            repos,
            color: color.trim().to_string(),
            icon: icon.trim().to_string(),
            aliases,
            favorite,
            updated_ms,
        })
    }

    /// Whether `repo` is a member of this group.
    #[must_use]
    pub fn contains(&self, repo: &str) -> bool {
        self.repos.iter().any(|member| member == repo)
    }
}

/// The per-workspace project reference (T3): the additive
/// `ProjectWorkspace.project` payload the dashboards group and order by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectRefPayload {
    /// The project's display name.
    pub name: String,
    /// The display color hint (empty when unset).
    #[serde(default)]
    pub color: String,
    /// The display icon hint (empty when unset).
    #[serde(default)]
    pub icon: String,
    /// Whether the project is a favorite (the ordering pin, T2).
    #[serde(default)]
    pub favorite: bool,
}

/// The resolved project binding of one matched tab (T3): the primary repo
/// is the engine's bind, the alternates are its project siblings.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectBinding {
    /// The project the primary repo belongs to.
    pub project: String,
    /// The repo the tab bound to.
    pub primary: String,
    /// The project's other repos, sorted (the deterministic alternates).
    pub alternates: Vec<String>,
}

/// The in-memory directory of project groups (T1), keyed by name. The
/// daemon holds the authoritative copy and mirrors it into the store (T4).
#[derive(Debug, Clone, Default)]
pub struct ProjectDirectory {
    groups: BTreeMap<String, ProjectGroup>,
}

impl ProjectDirectory {
    /// An empty directory.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts (or replaces) one validated group (T2 create/edit). Names
    /// are unique: re-upserting replaces the previous group.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError`] when the group is invalid or the
    /// directory cap is reached (INV-13).
    pub fn upsert(&mut self, group: ProjectGroup) -> Result<(), ProjectError> {
        if !self.groups.contains_key(&group.name) && self.groups.len() >= PROJECTS_CAP {
            return Err(ProjectError::DirectoryFull);
        }
        self.groups.insert(group.name.clone(), group);
        Ok(())
    }

    /// Removes one group by name; `true` when it existed.
    pub fn remove(&mut self, name: &str) -> bool {
        self.groups.remove(name).is_some()
    }

    /// The group with exactly this name (T2 lookups), as opposed to
    /// [`ProjectDirectory::group_of`] which resolves membership.
    #[must_use]
    pub fn group_by_name(&self, name: &str) -> Option<&ProjectGroup> {
        self.groups.get(name)
    }

    /// The group containing `repo`, when grouped (T3).
    #[must_use]
    pub fn group_of(&self, repo: &str) -> Option<&ProjectGroup> {
        self.groups.values().find(|group| group.contains(repo))
    }

    /// The additive workspace payload for `repo` (T3 wire-up).
    #[must_use]
    pub fn ref_for(&self, repo: &str) -> Option<ProjectRefPayload> {
        self.group_of(repo).map(|group| ProjectRefPayload {
            name: group.name.clone(),
            color: group.color.clone(),
            icon: group.icon.clone(),
            favorite: group.favorite,
        })
    }

    /// The resolved project binding for `repo` (T3): the primary plus the
    /// sorted alternates.
    #[must_use]
    pub fn binding_for(&self, repo: &str) -> Option<ProjectBinding> {
        let group = self.group_of(repo)?;
        Some(ProjectBinding {
            project: group.name.clone(),
            primary: repo.to_string(),
            alternates: group
                .repos
                .iter()
                .filter(|member| member.as_str() != repo)
                .cloned()
                .collect(),
        })
    }

    /// The declared aliases whose group contains `repo` (T3 match
    /// channel), sorted with their group names.
    #[must_use]
    pub fn aliases_for(&self, repo: &str) -> Vec<(&str, &str)> {
        let mut pairs: Vec<(&str, &str)> = self
            .groups
            .values()
            .filter(|group| group.contains(repo))
            .flat_map(|group| {
                group
                    .aliases
                    .iter()
                    .map(move |alias| (alias.as_str(), group.name.as_str()))
            })
            .collect();
        pairs.sort_unstable();
        pairs
    }

    /// Every group, sorted by name (the settings list; deterministic).
    pub fn iter(&self) -> impl Iterator<Item = &ProjectGroup> {
        self.groups.values()
    }

    /// The number of groups.
    #[must_use]
    pub fn len(&self) -> usize {
        self.groups.len()
    }

    /// Whether the directory is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}

/// One discovered repository descriptor for the suggester (T1): the
/// discovery name, its path (the monorepo-structure signal) and the
/// remote's org segment when known.
#[derive(Debug, Clone)]
pub struct RepoDescriptor {
    /// The repository name (the discovery key).
    pub name: String,
    /// The repository path; its parent directory is the structure signal.
    pub path: std::path::PathBuf,
    /// The remote `owner` segment, when the remote carried one.
    pub org: Option<String>,
}

/// Auto-suggests groups (T1): org names, shared parent directories
/// (monorepo-style layouts) and co-edit patterns above
/// [`CO_EDIT_MIN_WEIGHT`]. Pure and deterministic (A2): the suggestions
/// are sorted by name, already-grouped repos stay out of structure and
/// org suggestions, and names colliding with existing groups are skipped.
#[must_use]
pub fn suggest_groups(
    repos: &[RepoDescriptor],
    co_edits: &[(String, String, u32)],
    existing: &ProjectDirectory,
    now_ms: u64,
) -> Vec<ProjectGroup> {
    let grouped = |repo: &str| existing.group_of(repo).is_some();
    let mut suggestions: BTreeMap<String, Vec<String>> = BTreeMap::new();

    // Org names (T1): orgs with at least two ungrouped repos.
    let mut by_org: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for repo in repos {
        if let Some(org) = repo.org.as_deref()
            && !org.is_empty()
            && !grouped(&repo.name)
        {
            by_org.entry(org).or_default().push(&repo.name);
        }
    }
    for (org, members) in by_org {
        if members.len() >= 2 {
            suggestions
                .entry(org.to_string())
                .or_default()
                .extend(members.into_iter().map(String::from));
        }
    }

    // Monorepo structure (T1): shared parent directories with at least
    // two ungrouped repos; the parent's file name names the group.
    let mut by_dir: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for repo in repos {
        if grouped(&repo.name) {
            continue;
        }
        if let Some(parent) = repo.path.parent()
            && let Some(label) = parent.file_name().and_then(|name| name.to_str())
            && !label.is_empty()
        {
            by_dir
                .entry(label.to_string())
                .or_default()
                .push(&repo.name);
        }
    }
    for (label, members) in by_dir {
        if members.len() >= 2 {
            suggestions
                .entry(label)
                .or_default()
                .extend(members.into_iter().map(String::from));
        }
    }

    // Co-edit patterns (T1): pairs above the weight threshold group
    // together regardless of current membership — the observed relation
    // is the suggestion.
    let mut best: BTreeMap<(String, String), u32> = BTreeMap::new();
    for (a, b, weight) in co_edits {
        let key = if a <= b {
            (a.clone(), b.clone())
        } else {
            (b.clone(), a.clone())
        };
        if key.0 == key.1 {
            continue;
        }
        let slot = best.entry(key).or_insert(0);
        if *weight > *slot {
            *slot = *weight;
        }
    }
    for ((a, b), weight) in best {
        if weight >= CO_EDIT_MIN_WEIGHT {
            suggestions
                .entry(format!("{a} + {b}"))
                .or_default()
                .extend([a, b]);
        }
    }

    suggestions
        .into_iter()
        .filter(|(name, _)| !existing.iter().any(|group| group.name == *name))
        .take(PROJECTS_CAP)
        .filter_map(|(name, members)| {
            ProjectGroup::new(name.as_str(), members, "", "", Vec::new(), false, now_ms).ok()
        })
        .collect()
}
