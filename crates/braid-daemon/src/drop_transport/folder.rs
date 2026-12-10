//! The watched-folder drop transport (M135 T1): a directory the agent
//! writes drops into — an iCloud Drive folder is the same transport with
//! the Drive path as the root. Fetches ride `file://` descriptors through
//! the manager's local source, so the pipeline is the audited one.

use super::{DropEntry, DropFetchPlan, DropListing, DropTransport, TransportPollState};
use anyhow::{Context, Result, anyhow};
use std::path::{Path, PathBuf};

/// The local watched folder transport (M135 T1): a directory the agent
/// writes drops into — including an iCloud Drive folder, which is the
/// same transport with the Drive path as the root. The fetch descriptor
/// is a `file://` URL, so the download rides the manager's local source
/// (same `.part`/inspection/rename pipeline).
pub struct FolderTransport {
    root: PathBuf,
    delete_consumed: bool,
}

impl FolderTransport {
    /// Builds the watched-folder transport.
    pub(crate) fn new(root: PathBuf, delete_consumed: bool) -> Self {
        Self {
            root,
            delete_consumed,
        }
    }
}

impl FolderTransport {
    /// The folder fingerprint (T2): the sorted `name:size` pairs — a cheap
    /// pure read that turns a re-scan into an "unchanged" answer.
    fn fingerprint(entries: &[(String, u64)]) -> String {
        let mut parts: Vec<String> = entries
            .iter()
            .map(|(name, size)| format!("{name}:{size}"))
            .collect();
        parts.sort();
        parts.join("|")
    }

    async fn scan(&self) -> Result<(Vec<DropEntry>, String)> {
        let mut dir = tokio::fs::read_dir(&self.root)
            .await
            .with_context(|| format!("drop folder unreadable: {}", self.root.display()))?;
        let mut files: Vec<(String, u64)> = Vec::new();
        while let Some(entry) = dir
            .next_entry()
            .await
            .context("drop folder iteration failed")?
        {
            // A file removed mid-scan is not an error.
            let Ok(metadata) = entry.metadata().await else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            files.push((name, metadata.len()));
        }
        let fingerprint = Self::fingerprint(&files);
        let entries = files
            .into_iter()
            .map(|(name, size)| DropEntry {
                id: name.clone(),
                name,
                size,
            })
            .collect();
        Ok((entries, fingerprint))
    }
}

#[async_trait::async_trait]
impl DropTransport for FolderTransport {
    fn kind(&self) -> &'static str {
        "folder"
    }

    async fn list(
        &self,
        state: Option<&TransportPollState>,
    ) -> Result<(DropListing, TransportPollState)> {
        let (entries, fingerprint) = self.scan().await?;
        let next = TransportPollState {
            condition: Some(fingerprint),
        };
        if let Some(previous) = state.and_then(|state| state.condition.as_deref())
            && Some(previous) == next.condition.as_deref()
        {
            return Ok((
                DropListing {
                    entries: Vec::new(),
                    unchanged: true,
                },
                next,
            ));
        }
        Ok((
            DropListing {
                entries,
                unchanged: false,
            },
            next,
        ))
    }

    async fn fetch_plan(&self, entry: &DropEntry) -> Result<DropFetchPlan> {
        // The id is the file name inside the configured root — refuse any
        // traversal or absolute component in the id itself before the join
        // (INV-11: untrusted names are data).
        let id_path = Path::new(&entry.id);
        if id_path.components().any(|component| {
            component == std::path::Component::ParentDir
                || component == std::path::Component::RootDir
        }) {
            return Err(anyhow!(
                "drop entry {} escapes the configured folder",
                entry.id
            ));
        }
        let candidate = self.root.join(id_path);
        Ok(DropFetchPlan {
            url: format!("file://{}", candidate.display()),
            headers: Vec::new(),
        })
    }

    async fn delete(&self, entry: &DropEntry) -> Result<()> {
        if !self.delete_consumed {
            return Ok(());
        }
        let candidate = self.root.join(&entry.id);
        tokio::fs::remove_file(&candidate)
            .await
            .with_context(|| format!("drop folder consume failed: {}", candidate.display()))?;
        Ok(())
    }
}
