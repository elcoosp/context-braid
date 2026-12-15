//! The M134 archive-inspection seam (`docs/milestones/M134.md`): inspect
//! archives **before** they touch a repo — structure, risks, secrets and
//! a bounded summary, with zero extraction.
//!
//! > **T1.** Parse central directory; detect zip-slip (`..`, absolute),
//! > symlinks outside root, device files, duplicates differing by case,
//! > zip-bombs (ratio and total size), executables/scripts, hidden dirs
//! > (`.git`, `.env`), embedded archives.
//! > **T2.** Produce `safety_report{level: ok|warn|block, findings[]}`
//! > and a file tree with sizes; integrate secret scanner (M85).
//! > **T3.** Hard limits and streaming extraction library; fuzz the
//! > parser (M25 harness).
//!
//! The parser is **total and bounded** (INV-11: untrusted content is
//! data; INV-13: bounded resources): it reads the end-of-central-directory
//! record, then the central directory (capped), then bounded metadata
//! slices — entry payloads are decompressed only for capped content
//! scans (symlink targets, secret-scan text), never for classification.
//! A 1 GB-logical archive therefore inspects in metadata-only time with
//! flat memory (A2). Malformed input fails closed: `Err` or a `block`
//! report, never a panic (the M25 fuzz target `fuzz_inspect_archive` and
//! the proptest suite pin this).

use anyhow::{Result, anyhow};
use braid_model::artifact::SafetyVerdict;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;
use zip::ZipArchive;

/// The central-directory read cap (a hostile `cd_size` cannot make the
/// inspector buffer more than this).
const MAX_CENTRAL_DIR_BYTES: u64 = 16 * 1024 * 1024;
/// How far back from the file end the EOCD record may live (comment).
const MAX_EOCD_TAIL: u64 = 22 + 65_536;
/// Maximum symlink-target bytes read for the escape check.
const MAX_SYMLINK_TARGET_BYTES: u64 = 4096;
/// Findings recorded per inspection before the scan stops (INV-13).
const MAX_FINDINGS: usize = 4096;
/// Hints recorded per scanned entry (INV-13).
const MAX_HINTS_PER_ENTRY: usize = 8;
/// unix `version_made_by` high byte (mode bits are meaningful).
const MADE_BY_UNIX: u16 = 3;

/// A seekable, readable untrusted source (in-memory bytes, a file, a
/// socket stream — anything the inspector reads through).
pub trait ReadSeek: Read + Seek {}

impl<T: Read + Seek> ReadSeek for T {}

/// Hard limits the inspector enforces before trusting anything (T3).
#[derive(Debug, Clone)]
pub struct InspectionLimits {
    /// Total uncompressed bytes the archive may claim.
    pub max_total_uncompressed: u64,
    /// Per-entry expansion ratio (`uncompressed / compressed`).
    pub max_ratio: u64,
    /// Compressed sizes at or below this floor are exempt from the ratio
    /// check (small legitimately-compressible files).
    pub max_ratio_floor: u64,
    /// Maximum entries parsed (a hostile count never allocates).
    pub max_entries: usize,
    /// Maximum entry-name bytes.
    pub max_entry_name_bytes: usize,
    /// Decompressed bytes scanned per entry (symlink target + secrets).
    pub max_content_scan_bytes: u64,
    /// Total decompressed bytes the secret scan may spend.
    pub max_total_scan_bytes: u64,
}

impl Default for InspectionLimits {
    fn default() -> Self {
        Self {
            max_total_uncompressed: 1024 * 1024 * 1024, // 1 GiB (A2)
            max_ratio: 200,
            max_ratio_floor: 4 * 1024,
            max_entries: 65_536,
            max_entry_name_bytes: 1024,
            max_content_scan_bytes: 64 * 1024,
            max_total_scan_bytes: 16 * 1024 * 1024,
        }
    }
}

impl InspectionLimits {
    /// Tight caps for the corpus/property suites (fail fast, tiny memory).
    #[must_use]
    pub fn test_limits() -> Self {
        Self {
            max_total_uncompressed: 64 * 1024,
            max_ratio: 200,
            max_ratio_floor: 4 * 1024,
            max_entries: 256,
            max_entry_name_bytes: 1024,
            max_content_scan_bytes: 64 * 1024,
            max_total_scan_bytes: 1024 * 1024,
        }
    }
}

/// The report level (T2: `ok | warn | block`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafetyLevel {
    /// Nothing actionable.
    Ok,
    /// Findings for review; the artifact stays usable.
    Warn,
    /// The archive must not be applied/extracted (INV-11, INV-12).
    Block,
}

/// One detection (T2 `findings[]`).
#[derive(Debug, Clone)]
pub struct SafetyFinding {
    /// The machine-readable code (see [`FindingCode`]).
    pub code: FindingCode,
    /// How severe the code is.
    pub severity: FindingSeverity,
    /// The entry the finding is about, when entry-scoped.
    pub entry: Option<String>,
    /// A bounded, human-readable detail (untrusted names are data —
    /// truncated and quoted, never executed, INV-11).
    pub detail: String,
}

/// Finding severities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingSeverity {
    /// Review before applying.
    Warn,
    /// Never extract/apply this archive.
    Block,
}

/// The detection vocabulary (`as_str()` values are stable wire strings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingCode {
    /// A `..` segment, backslash traversal or NUL byte in a name.
    ZipSlip,
    /// An absolute path (leading `/`, drive letter, UNC).
    AbsolutePath,
    /// A relative symlink (review before apply).
    Symlink,
    /// A symlink escaping the extraction root (or unreadable: fail
    /// closed).
    SymlinkEscape,
    /// A character/block device entry.
    DeviceEntry,
    /// Two entries differ only by ASCII case (filesystem-collision).
    CaseDuplicate,
    /// A single entry's claimed expansion exceeds the ratio cap.
    ZipBombRatio,
    /// The total claimed expansion exceeds the total budget.
    ZipBombTotal,
    /// An executable/script entry (mode bits).
    Executable,
    /// `.git` or `.env` rides inside the archive.
    HiddenPath,
    /// A nested archive rides inside the archive.
    EmbeddedArchive,
    /// Encrypted entry: content cannot be verified.
    Encrypted,
    /// An entry name exceeds the name budget.
    NameTooLong,
    /// The central directory claims more entries than the cap allows.
    EntryCountExceeded,
    /// The M85 scanner flagged content.
    SecretHit,
    /// Local-header sanity failed for an entry.
    UnreadableEntry,
    /// The central directory claims no payload for an entry that carries
    /// data or a data descriptor — the expansion caps cannot be verified.
    UnverifiedSizes,
}

impl FindingCode {
    /// The stable wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ZipSlip => "zip_slip",
            Self::AbsolutePath => "absolute_path",
            Self::Symlink => "symlink",
            Self::SymlinkEscape => "symlink_escape",
            Self::DeviceEntry => "device_entry",
            Self::CaseDuplicate => "case_duplicate",
            Self::ZipBombRatio => "zip_bomb_ratio",
            Self::ZipBombTotal => "zip_bomb_total",
            Self::Executable => "executable",
            Self::HiddenPath => "hidden_path",
            Self::EmbeddedArchive => "embedded_archive",
            Self::Encrypted => "encrypted",
            Self::NameTooLong => "name_too_long",
            Self::EntryCountExceeded => "entry_count_exceeded",
            Self::SecretHit => "secret_hit",
            Self::UnreadableEntry => "unreadable_entry",
            Self::UnverifiedSizes => "unverified_sizes",
        }
    }
}

/// One file-tree row (T2: "a file tree with sizes").
#[derive(Debug, Clone)]
pub struct EntryInfo {
    /// The entry name (truncated to the limit).
    pub name: String,
    /// Claimed compressed size (from the central directory).
    pub compressed_size: u64,
    /// Claimed uncompressed size.
    pub uncompressed_size: u64,
    /// Directory entry.
    pub is_dir: bool,
}

/// The rich inspection report (T2). The M131 artifact-model projection is
/// [`ArchiveReport::to_model_report`].
#[derive(Debug, Clone)]
pub struct ArchiveReport {
    /// The rolled-up level (any block → block; else any warn → warn).
    pub level: SafetyLevel,
    /// The findings, in parse order.
    pub findings: Vec<SafetyFinding>,
    /// The bounded file tree.
    pub entries: Vec<EntryInfo>,
    /// Entries the central directory claims in total.
    pub claimed_entries: usize,
    /// `true` when parsing stopped early (limits hit).
    pub truncated: bool,
}

impl ArchiveReport {
    /// The [`SafetyVerdict`] this report maps to.
    #[must_use]
    pub fn verdict(&self) -> SafetyVerdict {
        match self.level {
            SafetyLevel::Ok => SafetyVerdict::Clean,
            SafetyLevel::Warn => SafetyVerdict::Suspicious,
            SafetyLevel::Block => SafetyVerdict::Blocked,
        }
    }

    /// The M131 artifact-model projection (`SafetyReport{verdict, notes}`)
    /// with bounded notes.
    #[must_use]
    pub fn to_model_report(&self) -> braid_model::artifact::SafetyReport {
        let mut notes = format!(
            "{} of {} entries inspected; {} finding(s)",
            self.entries.len(),
            self.claimed_entries,
            self.findings.len()
        );
        for finding in self.findings.iter().take(6) {
            // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
            let _ = write!(
                notes,
                ", {}{}",
                finding.code.as_str(),
                finding
                    .entry
                    .as_deref()
                    .map_or_else(String::new, |name| format!("({})", bound(name, 60)))
            );
        }
        if self.truncated {
            notes.push_str("; report truncated by limits");
        }
        braid_model::artifact::SafetyReport {
            verdict: self.verdict(),
            notes: bound(&notes, 240),
        }
    }
}

/// Bounds a string to `max` chars on char boundaries (INV-13; untrusted
/// names never appear unbounded in findings or notes).
fn bound(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The secret-scanner seam (T2 "integrate secret scanner (M85)"): the
/// crate stays dependency-light; the daemon adapts the M85 scanner.
pub trait EntrySecretScanner: Send + Sync {
    /// Scans one text entry; returns the hints worth reporting.
    fn scan_entry(&self, entry_name: &str, text: &str) -> Vec<SecretHint>;
}

/// One scanner hit.
#[derive(Debug, Clone)]
pub struct SecretHint {
    /// The scanner's rule id.
    pub rule_id: String,
    /// The entry the hint is about.
    pub entry: String,
}

/// The archive-inspection seam: one implementation per container format.
pub trait ArchiveInspector: Send + Sync {
    /// Inspects the archive; `Err` means "not parseable — reject" (fail
    /// closed). No extraction ever happens.
    ///
    /// # Errors
    ///
    /// Returns an error when the byte stream is not a parseable archive:
    /// no end-of-central-directory record, a central directory out of
    /// bounds, or a broken zip64 chain. Callers must fail closed.
    fn inspect<'a>(&self, data: Box<dyn ReadSeek + 'a>) -> Result<ArchiveReport>;
}

/// The ZIP inspector (T1): hand-rolled bounded central-directory parse.
#[derive(Clone)]
pub struct ZipInspector {
    limits: InspectionLimits,
    secret_scanner: Option<Arc<dyn EntrySecretScanner>>,
}

impl ZipInspector {
    /// An inspector with `limits` and no scanner attached.
    #[must_use]
    pub fn new(limits: InspectionLimits) -> Self {
        Self {
            limits,
            secret_scanner: None,
        }
    }

    /// Attaches the M85 scanner adapter (T2).
    #[must_use]
    pub fn with_secret_scanner(mut self, scanner: Arc<dyn EntrySecretScanner>) -> Self {
        self.secret_scanner = Some(scanner);
        self
    }
}

/// Records one finding unless the report hit the findings cap (INV-13).
fn push_finding(
    findings: &mut Vec<SafetyFinding>,
    code: FindingCode,
    severity: FindingSeverity,
    entry: Option<String>,
    detail: String,
) {
    if findings.len() < MAX_FINDINGS {
        findings.push(SafetyFinding {
            code,
            severity,
            entry,
            detail,
        });
    }
}

// The archive-inspection seam: one implementation per container format.
impl ArchiveInspector for ZipInspector {
    fn inspect<'a>(&self, data: Box<dyn ReadSeek + 'a>) -> Result<ArchiveReport> {
        let mut data = data;
        let file_len = data.seek(SeekFrom::End(0))?;
        let mut report = ArchiveReport {
            level: SafetyLevel::Ok,
            findings: Vec::new(),
            entries: Vec::new(),
            claimed_entries: 0,
            truncated: false,
        };
        let eocd = locate_eocd(&mut data, file_len)?;
        let (total, cd_size, cd_offset) = resolve_counts(&mut data, file_len, &eocd)?;
        let claimed = usize::try_from(total).unwrap_or(usize::MAX);
        report.claimed_entries = claimed;
        if claimed > self.limits.max_entries {
            push_finding(
                &mut report.findings,
                FindingCode::EntryCountExceeded,
                FindingSeverity::Block,
                None,
                format!(
                    "central directory claims {total} entries, cap is {}",
                    self.limits.max_entries
                ),
            );
            report.truncated = true;
            roll_up(&mut report);
            return Ok(report);
        }
        if u64::from(cd_size) > MAX_CENTRAL_DIR_BYTES
            || u64::from(cd_offset) > file_len
            || u64::from(cd_offset) + u64::from(cd_size) > file_len
        {
            return Err(anyhow!("central directory out of bounds"));
        }
        data.seek(SeekFrom::Start(u64::from(cd_offset)))?;
        let mut cd = vec![0_u8; usize::try_from(cd_size).unwrap_or(0)];
        data.read_exact(&mut cd)?;

        let mut cursor = Cursor::new(&cd[..]);
        let mut seen_lower: HashSet<String> = HashSet::new();
        let mut total_uncompressed = 0_u64;
        let mut content_tasks: Vec<ContentTask> = Vec::new();
        let mut scan_budget = self.limits.max_total_scan_bytes;

        for index in 0..claimed {
            let Some(entry) = parse_entry(&mut cursor) else {
                push_finding(
                    &mut report.findings,
                    FindingCode::UnreadableEntry,
                    FindingSeverity::Warn,
                    None,
                    format!("central directory entry {index} is malformed"),
                );
                report.truncated = true;
                break;
            };
            let index_u = index;
            classify_entry(
                self,
                &entry,
                &mut seen_lower,
                &mut total_uncompressed,
                &mut report,
            );
            if !check_local_header(&mut data, entry.local_offset, file_len) {
                push_finding(
                    &mut report.findings,
                    FindingCode::UnreadableEntry,
                    FindingSeverity::Warn,
                    Some(bound(&entry.name, 60)),
                    "local header missing or out of bounds".to_string(),
                );
            }
            if index_u < self.limits.max_entries {
                report.entries.push(EntryInfo {
                    name: bound(&entry.name, self.limits.max_entry_name_bytes),
                    compressed_size: entry.compressed_size,
                    uncompressed_size: entry.uncompressed_size,
                    is_dir: entry.is_dir,
                });
            }
            schedule_content_tasks(self, &entry, index_u, &mut content_tasks, &mut scan_budget);
        }
        run_content_tasks(self, data, &content_tasks, &mut report);
        roll_up(&mut report);
        Ok(report)
    }
}

/// One central-directory entry's parsed metadata.
struct CentralEntry {
    made_by: u16,
    flags: u16,
    compressed_size: u64,
    uncompressed_size: u64,
    name: String,
    mode: u32,
    is_dir: bool,
    local_offset: u64,
}

fn le_u16(buf: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([buf[at], buf[at + 1]])
}

fn le_u32(buf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

/// Locates the EOCD record by backward scan over the bounded tail.
fn locate_eocd(data: &mut dyn ReadSeek, file_len: u64) -> Result<Eocd> {
    if file_len < 22 {
        return Err(anyhow!("file too small to be an archive"));
    }
    let tail = file_len.min(MAX_EOCD_TAIL);
    data.seek(SeekFrom::End(-i64::try_from(tail)?))?;
    let mut buf = vec![0_u8; usize::try_from(tail).unwrap_or(0)];
    data.read_exact(&mut buf)?;
    let sig = [0x50_u8, 0x4b, 0x05, 0x06];
    let last = buf.len().saturating_sub(22);
    let found = (0..=last).rev().find(|&at| buf[at..at + 4] == sig);
    let Some(at) = found else {
        return Err(anyhow!("no end-of-central-directory record"));
    };
    Ok(Eocd {
        total: le_u16(&buf, at + 10),
        cd_size: le_u32(&buf, at + 12),
        cd_offset: le_u32(&buf, at + 16),
        // Absolute offset just past this 22-byte EOCD record: the tail
        // starts at `file_len - tail`, the record at `at`, and EOCD is
        // 22 bytes long.
        record_end: file_len - tail + u64::try_from(at + 22).unwrap_or(0),
    })
}

struct Eocd {
    total: u16,
    cd_size: u32,
    cd_offset: u32,
    /// Absolute offset just past the EOCD record (for the zip64 locator).
    record_end: u64,
}

/// Resolves zip64 counts when the zip32 fields are saturated (T3 hard
/// limits: a bogus zip64 chain fails closed).
fn resolve_counts(data: &mut dyn ReadSeek, file_len: u64, eocd: &Eocd) -> Result<(u64, u32, u32)> {
    let saturated =
        eocd.total == 0xFFFF || eocd.cd_size == 0xFFFF_FFFF || eocd.cd_offset == 0xFFFF_FFFF;
    if !saturated {
        return Ok((u64::from(eocd.total), eocd.cd_size, eocd.cd_offset));
    }
    // The 20-byte zip64 locator sits immediately *before* the 22-byte
    // EOCD record, so it starts at `record_end - 42` (APPNOTE §4.3.9.5);
    // reading the last 20 bytes of the EOCD itself would reject every
    // well-formed zip64 archive.
    if eocd.record_end < 42 || eocd.record_end > file_len {
        return Err(anyhow!("zip64 locator out of bounds"));
    }
    data.seek(SeekFrom::Start(eocd.record_end - 42))?;
    let mut locator = [0_u8; 20];
    data.read_exact(&mut locator)?;
    if locator[0..4] != [0x50, 0x4b, 0x06, 0x07] {
        return Err(anyhow!("zip64 locator missing"));
    }
    let z64_offset = u64::from_le_bytes([
        locator[8],
        locator[9],
        locator[10],
        locator[11],
        locator[12],
        locator[13],
        locator[14],
        locator[15],
    ]);
    if z64_offset > file_len || file_len - z64_offset < 56 {
        return Err(anyhow!("zip64 record out of bounds"));
    }
    data.seek(SeekFrom::Start(z64_offset))?;
    let mut record = [0_u8; 56];
    data.read_exact(&mut record)?;
    if record[0..4] != [0x50, 0x4b, 0x06, 0x06] {
        return Err(anyhow!("zip64 end record missing"));
    }
    let total = u64::from_le_bytes(record[32..40].try_into()?);
    let cd_size = u64::from_le_bytes(record[40..48].try_into()?);
    let cd_offset = u64::from_le_bytes(record[48..56].try_into()?);
    Ok((
        total,
        u32::try_from(cd_size).map_err(|_| anyhow!("zip64 central directory too large"))?,
        u32::try_from(cd_offset).map_err(|_| anyhow!("zip64 offset too large"))?,
    ))
}

/// Bytes still unread in the cursor's backing slice.
fn remaining(cursor: &Cursor<&[u8]>) -> usize {
    cursor
        .get_ref()
        .len()
        .saturating_sub(usize::try_from(cursor.position()).unwrap_or(usize::MAX))
}

/// Parses one 46-byte central-directory header + name (bounded).
fn parse_entry(cursor: &mut Cursor<&[u8]>) -> Option<CentralEntry> {
    let mut head = [0_u8; 46];
    cursor.read_exact(&mut head).ok()?;
    if head[0..4] != [0x50, 0x4b, 0x01, 0x02] {
        return None;
    }
    let made_by = le_u16(&head, 4);
    let flags = le_u16(&head, 8);
    let compressed = le_u32(&head, 20);
    let uncompressed = le_u32(&head, 24);
    let name_len = usize::from(le_u16(&head, 28));
    let extra_len = usize::from(le_u16(&head, 30));
    let comment_len = usize::from(le_u16(&head, 32));
    let external_attrs = le_u32(&head, 38);
    if name_len > remaining(cursor) {
        return None;
    }
    let mut name_buf = vec![0_u8; name_len];
    cursor.read_exact(&mut name_buf).ok()?;
    let mut extra = vec![0_u8; extra_len.min(remaining(cursor))];
    cursor.read_exact(&mut extra).ok()?;
    let skip = comment_len.min(remaining(cursor));
    cursor
        .seek(SeekFrom::Current(i64::try_from(skip).ok()?))
        .ok()?;
    let mode = if made_by >> 8 == MADE_BY_UNIX {
        external_attrs >> 16
    } else {
        0
    };
    let is_unix_dir = mode & 0o170_000 == 0o040_000 && mode != 0;
    let (compressed_size, uncompressed_size, local_offset) = resolve_zip64_entry(
        &extra,
        u64::from(compressed),
        u64::from(uncompressed),
        u64::from(le_u32(&head, 42)),
    );
    Some(CentralEntry {
        made_by,
        flags,
        compressed_size,
        uncompressed_size,
        name: String::from_utf8_lossy(&name_buf).into_owned(),
        mode,
        is_dir: name_buf.last() == Some(&b'/') || is_unix_dir,
        local_offset,
    })
}

/// Resolves the zip64 extra field (header id `0x0001`) when the zip32
/// central-directory fields carry their `0xFFFF_FFFF` saturation sentinels
/// (APPNOTE §4.5.3: the saturated fields appear in fixed order — original
/// size, compressed size, local offset, disk start). Returns
/// `(compressed_size, uncompressed_size, local_offset)`; a saturated field
/// the extra data does not resolve keeps the 4 GiB sentinel, which the
/// bomb checks fail closed on.
fn resolve_zip64_entry(
    extra: &[u8],
    compressed: u64,
    uncompressed: u64,
    local_offset: u64,
) -> (u64, u64, u64) {
    let mut at = 0usize;
    while at + 4 <= extra.len() {
        let id = u16::from_le_bytes([extra[at], extra[at + 1]]);
        let size = usize::from(u16::from_le_bytes([extra[at + 2], extra[at + 3]]));
        let body = at + 4;
        let end = (body + size).min(extra.len());
        at = end;
        if id != 0x0001 {
            continue;
        }
        let mut cursor = body;
        let mut out = (compressed, uncompressed, local_offset);
        let mut next_u64 = |bound: usize| -> Option<u64> {
            let start = cursor;
            cursor = start.checked_add(8)?;
            if cursor > bound {
                return None;
            }
            let bytes: [u8; 8] = extra[start..cursor].try_into().ok()?;
            Some(u64::from_le_bytes(bytes))
        };
        // Fixed order: original (uncompressed) size, then compressed size,
        // then the local-header offset. A sequence the extra data cannot
        // satisfy leaves the remaining saturated fields at their sentinel
        // (the bomb checks fail closed on 4 GiB claims).
        if out.1 == 0xFFFF_FFFF
            && let Some(value) = next_u64(end)
        {
            out.1 = value;
        }
        if out.0 == 0xFFFF_FFFF
            && let Some(value) = next_u64(end)
        {
            out.0 = value;
        }
        if out.2 == 0xFFFF_FFFF
            && let Some(value) = next_u64(end)
        {
            out.2 = value;
        }
        return out;
    }
    (compressed, uncompressed, local_offset)
}

impl CentralEntry {
    /// True when the entry is a symlink under unix mode bits.
    fn is_symlink(&self) -> bool {
        self.made_by >> 8 == MADE_BY_UNIX && self.mode & 0o170_000 == 0o120_000
    }

    /// True when the entry is a character or block device.
    fn is_device(&self) -> bool {
        self.made_by >> 8 == MADE_BY_UNIX && matches!(self.mode & 0o170_000, 0o020_000 | 0o060_000)
    }
}

/// The T1 classification for one entry (metadata only — no payload reads).
fn classify_entry(
    inspector: &ZipInspector,
    entry: &CentralEntry,
    seen_lower: &mut HashSet<String>,
    total_uncompressed: &mut u64,
    report: &mut ArchiveReport,
) {
    let limits = &inspector.limits;
    let name = bound(&entry.name, limits.max_entry_name_bytes);
    let normalized = entry.name.replace('\\', "/");

    if entry.name.contains('\0') {
        push_finding(
            &mut report.findings,
            FindingCode::ZipSlip,
            FindingSeverity::Block,
            Some(name.clone()),
            "NUL byte in entry name".to_string(),
        );
    }
    if normalized.split('/').any(|seg| seg == "..") {
        push_finding(
            &mut report.findings,
            FindingCode::ZipSlip,
            FindingSeverity::Block,
            Some(name.clone()),
            "traversal segment in path".to_string(),
        );
    }
    if normalized.starts_with('/')
        || normalized.starts_with("//")
        || normalized
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && normalized.as_bytes().get(1) == Some(&b':')
    {
        push_finding(
            &mut report.findings,
            FindingCode::AbsolutePath,
            FindingSeverity::Block,
            Some(name.clone()),
            "absolute path in archive".to_string(),
        );
    }
    if entry.name.len() > limits.max_entry_name_bytes {
        push_finding(
            &mut report.findings,
            FindingCode::NameTooLong,
            FindingSeverity::Warn,
            Some(name.clone()),
            "entry name exceeds the name budget".to_string(),
        );
    }
    if entry.flags & 0x0001 != 0 {
        push_finding(
            &mut report.findings,
            FindingCode::Encrypted,
            FindingSeverity::Warn,
            Some(name.clone()),
            "encrypted entry: content cannot be verified".to_string(),
        );
    }
    if entry.is_device() {
        push_finding(
            &mut report.findings,
            FindingCode::DeviceEntry,
            FindingSeverity::Block,
            Some(name.clone()),
            "device file in archive".to_string(),
        );
    }
    if !entry.is_dir && entry.mode & 0o111 != 0 && entry.made_by >> 8 == MADE_BY_UNIX {
        push_finding(
            &mut report.findings,
            FindingCode::Executable,
            FindingSeverity::Warn,
            Some(name.clone()),
            "executable entry".to_string(),
        );
    }
    let lower = normalized.to_lowercase();
    if !seen_lower.insert(lower.clone()) {
        push_finding(
            &mut report.findings,
            FindingCode::CaseDuplicate,
            FindingSeverity::Warn,
            Some(name.clone()),
            "duplicates an existing entry by case".to_string(),
        );
    }
    // Any path segment counts — `src/.env` and `docs/.git/config` are as
    // much hidden control paths as a root-level `.git`.
    if normalized
        .split('/')
        .any(|seg| seg == ".git" || seg == ".env")
        || lower == ".env"
    {
        push_finding(
            &mut report.findings,
            FindingCode::HiddenPath,
            FindingSeverity::Warn,
            Some(name.clone()),
            "hidden control path in archive".to_string(),
        );
    }
    if has_archive_ext(&lower) {
        push_finding(
            &mut report.findings,
            FindingCode::EmbeddedArchive,
            FindingSeverity::Warn,
            Some(name.clone()),
            "nested archive".to_string(),
        );
    }
    if entry.compressed_size > limits.max_ratio_floor
        && entry.uncompressed_size > entry.compressed_size.saturating_mul(limits.max_ratio)
    {
        push_finding(
            &mut report.findings,
            FindingCode::ZipBombRatio,
            FindingSeverity::Block,
            Some(name.clone()),
            format!("expansion ratio exceeds {}", limits.max_ratio),
        );
    }
    // A non-directory entry claiming zero payload either carries a data
    // descriptor (bit 3: sizes live after the data) or contradicts its own
    // compressed size — either way the ratio/total caps below run on
    // unverifiable claims, so flag it instead of silently passing.
    if !entry.is_dir
        && entry.uncompressed_size == 0
        && (entry.compressed_size > 0 || entry.flags & 0x0008 != 0)
    {
        push_finding(
            &mut report.findings,
            FindingCode::UnverifiedSizes,
            FindingSeverity::Warn,
            Some(name.clone()),
            "entry claims no payload: expansion caps unverifiable".to_string(),
        );
    }
    *total_uncompressed = total_uncompressed.saturating_add(entry.uncompressed_size);
    if *total_uncompressed > limits.max_total_uncompressed {
        push_finding(
            &mut report.findings,
            FindingCode::ZipBombTotal,
            FindingSeverity::Block,
            Some(name.clone()),
            format!(
                "total expansion exceeds {} bytes",
                limits.max_total_uncompressed
            ),
        );
    }
}

fn has_archive_ext(lower_name: &str) -> bool {
    [".zip", ".gz", ".tgz", ".tar", ".7z", ".rar", ".jar", ".xz"]
        .iter()
        .any(|ext| lower_name.ends_with(ext))
}

/// A deferred payload read (only ever bounded).
enum ContentTask {
    /// Read the symlink target (≤ 4 KiB) for the escape check.
    Symlink { index: usize, name: String },
    /// Decompress ≤ cap bytes of a text entry for the M85 scanner.
    SecretScan {
        index: usize,
        name: String,
        cap: u64,
    },
}

fn schedule_content_tasks(
    inspector: &ZipInspector,
    entry: &CentralEntry,
    index: usize,
    tasks: &mut Vec<ContentTask>,
    scan_budget: &mut u64,
) {
    let index_u = index;
    if entry.is_symlink() {
        tasks.push(ContentTask::Symlink {
            index: index_u,
            name: bound(&entry.name, 120),
        });
        return;
    }
    if inspector.secret_scanner.is_none() || entry.is_dir {
        return;
    }
    let cap = entry
        .uncompressed_size
        .min(inspector.limits.max_content_scan_bytes);
    if cap == 0 || *scan_budget < cap || !is_text_like(&entry.name) {
        return;
    }
    *scan_budget -= cap;
    tasks.push(ContentTask::SecretScan {
        index: index_u,
        name: bound(&entry.name, 120),
        cap,
    });
}

const TEXT_EXTS: &[&str] = &[
    "txt",
    "ini",
    "md",
    "json",
    "yaml",
    "yml",
    "toml",
    "cfg",
    "conf",
    "properties",
    "rs",
    "py",
    "js",
    "ts",
    "sh",
    "bash",
    "zsh",
    "xml",
    "html",
    "css",
    "csv",
    "log",
    "sql",
    "env",
    "lock",
    "service",
    "socket",
    "plist",
];

fn is_text_like(name: &str) -> bool {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    TEXT_EXTS.contains(&ext) || lower == ".env"
}

/// Runs the deferred payload reads through the `zip` reader (bounded).
fn run_content_tasks<'a>(
    inspector: &ZipInspector,
    data: Box<dyn ReadSeek + 'a>,
    tasks: &[ContentTask],
    report: &mut ArchiveReport,
) {
    if tasks.is_empty() {
        return;
    }
    let Ok(mut archive) = ZipArchive::new(data) else {
        // The reader cannot open what the metadata parser accepted —
        // fail closed for symlinks (INV-11), skip scans.
        for task in tasks {
            if let ContentTask::Symlink { name, .. } = task {
                push_finding(
                    &mut report.findings,
                    FindingCode::SymlinkEscape,
                    FindingSeverity::Block,
                    Some(name.clone()),
                    "symlink target unreadable: fail closed".to_string(),
                );
            }
        }
        return;
    };
    for task in tasks {
        match task {
            ContentTask::Symlink { index, name } => {
                let target = read_entry_prefix(&mut archive, *index, MAX_SYMLINK_TARGET_BYTES);
                let cap = usize::try_from(MAX_SYMLINK_TARGET_BYTES).unwrap_or(usize::MAX);
                match target {
                    // The prefix read is capped at MAX_SYMLINK_TARGET_BYTES:
                    // a target that fills the cap was likely truncated, so
                    // the `..`/absolute analysis would be unsound — fail
                    // closed like the unreadable branch.
                    Some(target) if target.len() < cap => {
                        let text = String::from_utf8_lossy(&target).replace('\\', "/");
                        let escapes = text.starts_with('/')
                            || text.split('/').any(|seg| seg == "..")
                            || (text.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                                && text.as_bytes().get(1) == Some(&b':'));
                        let (code, severity, detail) = if escapes {
                            (
                                FindingCode::SymlinkEscape,
                                FindingSeverity::Block,
                                "symlink escapes the extraction root".to_string(),
                            )
                        } else {
                            (
                                FindingCode::Symlink,
                                FindingSeverity::Warn,
                                "relative symlink".to_string(),
                            )
                        };
                        push_finding(
                            &mut report.findings,
                            code,
                            severity,
                            Some(name.clone()),
                            detail,
                        );
                    }
                    // Truncated (filled the cap) or unreadable: the escape
                    // analysis would be unsound, so fail closed.
                    Some(_) | None => {
                        push_finding(
                            &mut report.findings,
                            FindingCode::SymlinkEscape,
                            FindingSeverity::Block,
                            Some(name.clone()),
                            "symlink target unreadable: fail closed".to_string(),
                        );
                    }
                }
            }
            ContentTask::SecretScan { index, name, cap } => {
                if let Some(scanner) = &inspector.secret_scanner
                    && let Some(bytes) = read_entry_prefix(&mut archive, *index, *cap)
                {
                    let text = String::from_utf8_lossy(&bytes);
                    for hint in scanner
                        .scan_entry(name, &text)
                        .into_iter()
                        .take(MAX_HINTS_PER_ENTRY)
                    {
                        push_finding(
                            &mut report.findings,
                            FindingCode::SecretHit,
                            FindingSeverity::Warn,
                            Some(name.clone()),
                            format!("scanner rule {}", bound(&hint.rule_id, 60)),
                        );
                    }
                }
            }
        }
    }
}

/// Reads at most `cap` bytes of one entry (bounded, never panics).
fn read_entry_prefix(
    archive: &mut ZipArchive<Box<dyn ReadSeek + '_>>,
    index: usize,
    cap: u64,
) -> Option<Vec<u8>> {
    let file = archive.by_index(index).ok()?;
    let mut buf = Vec::new();
    file.take(cap).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Bounded local-header sanity: the claimed offset must hold the magic.
fn check_local_header(data: &mut dyn ReadSeek, offset: u64, file_len: u64) -> bool {
    if offset + 4 > file_len {
        return false;
    }
    if data.seek(SeekFrom::Start(offset)).is_err() {
        return false;
    }
    let mut magic = [0_u8; 4];
    if data.read_exact(&mut magic).is_err() {
        return false;
    }
    magic == [0x50, 0x4b, 0x03, 0x04]
}

/// Rolls finding severities up into the report level.
fn roll_up(report: &mut ArchiveReport) {
    report.level = if report
        .findings
        .iter()
        .any(|f| f.severity == FindingSeverity::Block)
    {
        SafetyLevel::Block
    } else if report
        .findings
        .iter()
        .any(|f| f.severity == FindingSeverity::Warn)
    {
        SafetyLevel::Warn
    } else {
        SafetyLevel::Ok
    };
}
