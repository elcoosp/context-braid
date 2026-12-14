//! The M207 sync-table SQL helpers (`docs/milestones/M207.md`): the
//! durable sync state — paired devices, replicated records and the
//! per-category toggles — behind the [`BraidStore`] seam. Split out of
//! `sqlite_impl.rs` to keep both files under the M1 A3 line budget.

use crate::store::{StoredSyncDevice, StoredSyncRecord};
use anyhow::{Context, Result};
use rusqlite::Connection;

/// Upserts one paired device row (M207 T1 pairing).
///
/// # Errors
///
/// Returns an error when the write fails.
pub fn remember_sync_device(conn: &Connection, device: &StoredSyncDevice) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_devices (device_id, name, pubkey, paired_at_ms, revoked)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(device_id) DO UPDATE SET
           name = excluded.name,
           pubkey = excluded.pubkey,
           revoked = excluded.revoked",
        rusqlite::params![
            device.device_id,
            device.name,
            device.pubkey,
            i64::try_from(device.paired_at_ms).unwrap_or(i64::MAX),
            i64::from(device.revoked),
        ],
    )
    .context("remembering sync device")?;
    Ok(())
}

/// Lists every paired device, oldest pairing first (M207 T2).
///
/// # Errors
///
/// Returns an error when the read fails.
pub fn list_sync_devices(conn: &Connection) -> Result<Vec<StoredSyncDevice>> {
    let mut statement = conn
        .prepare("SELECT device_id, name, pubkey, paired_at_ms, revoked FROM sync_devices")
        .context("listing sync devices")?;
    let rows = statement
        .query_map([], |row| {
            Ok(StoredSyncDevice {
                device_id: row.get(0)?,
                name: row.get(1)?,
                pubkey: row.get(2)?,
                paired_at_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                revoked: row.get::<_, i64>(4)? != 0,
            })
        })
        .context("reading sync devices")?;
    let mut devices: Vec<StoredSyncDevice> = rows
        .collect::<std::result::Result<_, _>>()
        .context("reading sync device rows")?;
    devices.sort_by(|a, b| {
        a.paired_at_ms
            .cmp(&b.paired_at_ms)
            .then_with(|| a.device_id.cmp(&b.device_id))
    });
    Ok(devices)
}

/// Revokes one paired device (M207 T2); returns whether a paired,
/// not-yet-revoked row matched (A1: revoked devices lose access).
///
/// # Errors
///
/// Returns an error when the write fails.
pub fn revoke_sync_device(conn: &Connection, device_id: &str, revoked_at_ms: u64) -> Result<bool> {
    let changed = conn
        .execute(
            "UPDATE sync_devices SET revoked = 1 WHERE device_id = ?1 AND revoked = 0",
            rusqlite::params![device_id,],
        )
        .context("revoking sync device")?;
    // the revoke timestamp is advisory: the update pins revoked = 1 (M29 rationale)
    let _ = revoked_at_ms;
    Ok(changed > 0)
}

/// Upserts one replicated sync record row (M207 T1).
///
/// # Errors
///
/// Returns an error when the write fails.
pub fn save_sync_record(conn: &Connection, record: &StoredSyncRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_records (category, key, value, clock_json, device, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(category, key) DO UPDATE SET
           value = excluded.value,
           clock_json = excluded.clock_json,
           device = excluded.device,
           updated_ms = excluded.updated_ms",
        rusqlite::params![
            record.category,
            record.key,
            record.value,
            record.clock_json,
            record.device,
            i64::try_from(record.updated_ms).unwrap_or(i64::MAX),
        ],
    )
    .context("saving sync record")?;
    Ok(())
}

/// Loads every sync record ordered by `(category, key)` (M207 T1).
///
/// # Errors
///
/// Returns an error when the read fails.
pub fn load_sync_records(conn: &Connection) -> Result<Vec<StoredSyncRecord>> {
    let mut statement = conn
        .prepare("SELECT category, key, value, clock_json, device, updated_ms FROM sync_records")
        .context("loading sync records")?;
    let rows = statement
        .query_map([], |row| {
            Ok(StoredSyncRecord {
                category: row.get(0)?,
                key: row.get(1)?,
                value: row.get(2)?,
                clock_json: row.get(3)?,
                device: row.get(4)?,
                updated_ms: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
            })
        })
        .context("reading sync records")?;
    rows.collect::<std::result::Result<_, _>>()
        .context("reading sync record rows")
}

/// Sets one per-category toggle (M207 T2).
///
/// # Errors
///
/// Returns an error when the write fails.
pub fn set_sync_category_enabled(conn: &Connection, category: &str, enabled: bool) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_category_enableds (category, enabled) VALUES (?1, ?2)
         ON CONFLICT(category) DO UPDATE SET enabled = excluded.enabled",
        rusqlite::params![category, i64::from(enabled)],
    )
    .context("setting sync category toggle")?;
    Ok(())
}

/// Reads the per-category toggles (M207 T2).
///
/// # Errors
///
/// Returns an error when the read fails.
pub fn sync_category_enableds(conn: &Connection) -> Result<Vec<(String, bool)>> {
    let mut statement = conn
        .prepare("SELECT category, enabled FROM sync_category_enableds")
        .context("reading sync category toggles")?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0))
        })
        .context("reading sync category toggle rows")?;
    let mut toggles: Vec<(String, bool)> = rows
        .collect::<std::result::Result<_, _>>()
        .context("reading sync category toggles")?;
    toggles.sort();
    Ok(toggles)
}
