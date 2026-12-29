//! M207 sync engine (`docs/milestones/M207.md`): the anti-entropy loop
//! over the M207 LWW-by-key merge — pairing registry checks, the
//! PSK-bound handshake, the sealed state exchange, per-category toggles
//! and revocation.
//!
//! One round (`sync_round` / `respond_round`) is a full-state exchange:
//! the initiator sends every enabled-category record, the responder
//! merges and replies with its own, both sides converge (A1) because
//! [`braid_model::sync::merge_records`] is deterministic and idempotent
//! (T3: duplicated frames replay harmlessly). Every round re-checks the
//! trust registry — a revoked device is refused before any state moves
//! (A1/T2).

use crate::macsync::pairing::{DeviceIdentity, PairingSecret, handshake_message};
use crate::macsync::record::{SyncCategory, SyncRecord};
use crate::macsync::session::RoundKeys;
use crate::macsync::transport::{SyncWire, WireFrame};
use anyhow::{Context, Result};
use braid_store::{BraidStore, StoredSyncDevice, StoredSyncRecord};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// The per-round exchange summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncStats {
    /// How many records this side sent.
    pub records_sent: usize,
    /// How many records this side received and merged.
    pub records_received: usize,
}

/// One Mac's sync engine: identity, pairing secret and the store-backed
/// sync state (devices, records, toggles).
pub struct SyncEngine {
    identity: DeviceIdentity,
    secret: PairingSecret,
    store: Arc<dyn BraidStore>,
    device_id_override: Option<String>,
}

impl SyncEngine {
    /// Builds an engine over `store` (the sync tables ride the same
    /// SQLite/in-memory store the rest of the daemon uses).
    #[must_use]
    pub fn new(
        identity: DeviceIdentity,
        secret: PairingSecret,
        store: Arc<dyn BraidStore>,
    ) -> Self {
        Self {
            identity,
            secret,
            store,
            device_id_override: None,
        }
    }

    /// Overrides the engine's device id (the A2 impostor test seam: the
    /// peer's registry row is unchanged, but the handshake signatures
    /// come from the impostor's own key).
    #[must_use]
    pub fn with_device_id(mut self, device_id: &str) -> Self {
        self.device_id_override = Some(device_id.to_string());
        self
    }

    /// This engine's device id.
    #[must_use]
    pub fn device_id(&self) -> &str {
        self.device_id_override
            .as_deref()
            .unwrap_or(self.identity.device_id())
    }

    /// The trust-registry row for this engine itself (what the peer
    /// stores when it pairs with us).
    #[must_use]
    pub fn paired_self(&self) -> StoredSyncDevice {
        StoredSyncDevice {
            device_id: self.device_id().to_string(),
            name: self.identity.name().to_string(),
            pubkey: self.identity.pubkey().to_vec(),
            paired_at_ms: 0,
            revoked: false,
        }
    }

    /// Adds (or refreshes) a paired device in the trust registry (T1
    /// pairing outcome).
    ///
    /// # Errors
    ///
    /// Returns an error when the registry write fails.
    pub fn remember_device(&self, device: &StoredSyncDevice) -> Result<()> {
        self.store.remember_sync_device(device)
    }

    /// Revokes a paired device (T2: "revoke devices"; A1: immediate).
    /// Returns whether a paired, not-yet-revoked row matched.
    ///
    /// # Errors
    ///
    /// Returns an error when the registry write fails.
    pub fn revoke_device(&self, device_id: &str, revoked_at_ms: u64) -> Result<bool> {
        self.store.revoke_sync_device(device_id, revoked_at_ms)
    }

    /// Applies a local change to one key: the record's clock merges the
    /// existing history and increments this device's counter (T1 LWW
    /// semantics), then the row persists.
    ///
    /// # Errors
    ///
    /// Returns an error when the store round-trip fails.
    pub fn local_change(
        &self,
        category: SyncCategory,
        key: &str,
        value: &serde_json::Value,
        updated_ms: u64,
    ) -> Result<SyncRecord> {
        let existing = self
            .store
            .load_sync_records()?
            .into_iter()
            .find(|row| row.category == category.as_str() && row.key == key)
            .map(|row| record_from_row(&row))
            .transpose()?;
        let mut clock = existing
            .as_ref()
            .map_or_else(Default::default, |record| record.clock.clone());
        clock.increment(self.device_id());
        let record = SyncRecord {
            category,
            key: key.to_string(),
            value: value.clone(),
            clock,
            device: self.device_id().to_string(),
            updated_ms,
        };
        self.store.save_sync_record(&record_to_row(&record))?;
        Ok(record)
    }

    /// The local view of one category's records (A1 convergence
    /// assertions).
    ///
    /// # Errors
    ///
    /// Returns an error when the store read fails.
    pub fn records(&self, category: SyncCategory) -> Result<Vec<SyncRecord>> {
        let mut out = Vec::new();
        for row in self.store.load_sync_records()? {
            if row.category == category.as_str() {
                out.push(record_from_row(&row)?);
            }
        }
        Ok(out)
    }

    /// Enables or disables a sync category (T2: per-category toggles).
    ///
    /// # Errors
    ///
    /// Returns an error when the store write fails.
    pub fn set_category_enabled(&self, category: SyncCategory, enabled: bool) -> Result<()> {
        self.store
            .set_sync_category_enabled(category.as_str(), enabled)
    }

    /// Whether `category` is enabled (absent toggles default to
    /// enabled).
    #[must_use]
    pub fn category_enabled(&self, category: SyncCategory) -> bool {
        // The toggles are opt-out: a category with no stored row syncs by
        // default, and `set_category_enabled(false)` is what disables it
        // (T2). Treating "no row" as disabled made a fresh engine sync
        // nothing — the acceptance exchange moved zero records.
        self.store
            .sync_category_enableds()
            .unwrap_or_default()
            .into_iter()
            .find(|(name, _)| name == category.as_str())
            .is_none_or(|(_, enabled)| enabled)
    }

    /// The trust-registry row for `device_id` — refused when missing or
    /// revoked (A1/T2).
    fn trusted_peer(&self, device_id: &str) -> Result<StoredSyncDevice> {
        let device = self
            .store
            .list_sync_devices()?
            .into_iter()
            .find(|device| device.device_id == device_id)
            .ok_or_else(|| anyhow::anyhow!("sync peer {device_id} is not paired"))?;
        if device.revoked {
            anyhow::bail!("sync peer {device_id} is revoked (A1: access lost immediately)");
        }
        Ok(device)
    }

    /// Sends this side's handshake Hello.
    fn send_hello(&self, wire: &mut impl SyncWire) -> Result<()> {
        let message = handshake_message(
            self.device_id(),
            &self.identity.pubkey(),
            &self.secret.transcript_digest(),
        );
        wire.send(WireFrame::Hello {
            device_id: self.device_id().to_string(),
            pubkey: self.identity.pubkey().to_vec(),
            signature: self.identity.sign(&message).to_bytes().to_vec(),
        })
        .context("sending the sync handshake")
    }

    /// Receives and verifies the peer's handshake: the registry row must
    /// exist, be un-revoked, and its pubkey must verify the PSK-bound
    /// signature (A2: a wrong short code or an unregistered key fails).
    ///
    /// `responder` selects the round-key role: the initiator derives
    /// `(self, peer)` directly, the responder derives the same secret
    /// material with the directions swapped ([`RoundKeys::derive_responder`]).
    /// Deriving both sides as `(self, peer)` produced two unrelated key
    /// sets, so no state frame ever opened and both peers then blocked on
    /// their next receive (the M207 acceptance hang).
    fn receive_hello(
        &self,
        wire: &mut impl SyncWire,
        responder: bool,
    ) -> Result<(String, RoundKeys)> {
        let frame = wire.receive().context("receiving the sync handshake")?;
        let WireFrame::Hello {
            device_id,
            pubkey,
            signature,
        } = frame
        else {
            anyhow::bail!("expected a sync handshake, got a state frame");
        };
        let device = self.trusted_peer(&device_id)?;
        if device.pubkey != pubkey {
            anyhow::bail!("sync peer {device_id} presented a foreign identity key (A2)");
        }
        let peer_key: [u8; 32] = pubkey
            .as_slice()
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad peer key length"))?;
        let message = handshake_message(&device_id, &peer_key, &self.secret.transcript_digest());
        let signature = ed25519_dalek::Signature::from_slice(&signature)
            .context("decoding the handshake signature")?;
        DeviceIdentity::verify(&pubkey, &message, &signature)
            .context("verifying the sync handshake (A2: paired peers only)")?;
        let keys = if responder {
            RoundKeys::derive_responder(&self.secret, &device_id, self.device_id())
        } else {
            RoundKeys::derive(&self.secret, self.device_id(), &device_id)
        };
        Ok((device_id, keys))
    }

    /// The enabled-category records as the wire payload.
    fn enabled_records(&self) -> Result<Vec<SyncRecord>> {
        let mut out = Vec::new();
        for category in SyncCategory::syncable() {
            if self.category_enabled(category) {
                out.extend(self.records(category)?);
            }
        }
        Ok(out)
    }

    /// Merges incoming records into the local state (T1: LWW by key with
    /// vector clocks; T2: the receiver's disabled categories never
    /// merge).
    fn merge_incoming(&self, incoming: &[SyncRecord]) -> Result<usize> {
        let mut merged = 0_usize;
        for remote in incoming {
            if !self.category_enabled(remote.category) {
                continue;
            }
            let mut local_row = None;
            for row in self.store.load_sync_records()? {
                if row.category == remote.category.as_str() && row.key == remote.key {
                    local_row = Some(record_from_row(&row)?);
                    break;
                }
            }
            let local = local_row;
            let winner = match local {
                Some(local) => {
                    if braid_model::sync::merge_records(&local, remote)
                        == braid_model::sync::MergeWinner::Local
                    {
                        local
                    } else {
                        remote.clone()
                    }
                }
                None => remote.clone(),
            };
            self.store.save_sync_record(&record_to_row(&winner))?;
            merged += 1;
        }
        Ok(merged)
    }

    /// Runs one full exchange as the initiator (A1): handshake, send the
    /// enabled state, receive and merge the peer's reply, drain any
    /// duplicated frames (T3).
    ///
    /// # Errors
    ///
    /// Returns an error for unpaired/revoked peers (A1/T2), handshake or
    /// AEAD failures (A2) and transport/store failures.
    pub fn sync_round(&mut self, wire: &mut impl SyncWire) -> Result<SyncStats> {
        // This side stays paired too: a fresh engine's registry holds only
        // the peers it was given, so the self row is registered on first
        // use — without it the "still paired" check failed every round
        // before the handshake even started.
        if self.trusted_peer(self.device_id()).is_err() {
            self.remember_device(&self.paired_self())?;
        }
        self.send_hello(wire)?;
        let (_, keys) = self.receive_hello(wire, false)?;
        let outgoing = self.enabled_records()?;
        let sent = outgoing.len();
        let payload = serde_json::to_vec(&outgoing).context("encoding the sync state")?;
        wire.send(WireFrame::Ciphertext {
            seq: 0,
            payload: keys.seal(0, &payload)?,
        })?;
        let received = self.receive_state(wire, &keys)?;
        let mut stats = SyncStats {
            records_sent: sent,
            records_received: received,
        };
        // T3: duplicated frames replay harmlessly — drain without
        // blocking and merge any extra state batches.
        stats.records_received += self.drain_replays(wire, &keys)?;
        Ok(stats)
    }

    /// Runs one exchange as the responder: verify, reply, merge.
    ///
    /// # Errors
    ///
    /// As [`Self::sync_round`].
    pub fn respond_round(&mut self, wire: &mut impl SyncWire) -> Result<SyncStats> {
        let (_, keys) = self.receive_hello(wire, true)?;
        self.send_hello(wire)?;
        let received = self.receive_state(wire, &keys)?;
        let outgoing = self.enabled_records()?;
        let sent = outgoing.len();
        let payload = serde_json::to_vec(&outgoing).context("encoding the sync state")?;
        wire.send(WireFrame::Ciphertext {
            seq: 1,
            payload: keys.seal(1, &payload)?,
        })?;
        let mut stats = SyncStats {
            records_sent: sent,
            records_received: received,
        };
        // The responder drains its inbound too: with the duplicating wire
        // the initiator's duplicated state frame would otherwise sit in
        // the queue and masquerade as the next round's handshake (the
        // next `receive_hello` errors on it, and the initiator then
        // times out waiting for a reply that never comes).
        stats.records_received += self.drain_replays(wire, &keys)?;
        Ok(stats)
    }

    /// Consumes the peer's duplicated state frames (T3) without blocking,
    /// merging each idempotent replay; returns the extra merged count.
    fn drain_replays(&self, wire: &mut impl SyncWire, keys: &RoundKeys) -> Result<usize> {
        let mut merged = 0_usize;
        while let Some(frame) = wire.try_receive()? {
            if let WireFrame::Ciphertext { seq, payload } = frame
                && let Ok(bytes) = keys.open(seq, &payload)
                && let Ok(incoming) = serde_json::from_slice::<Vec<SyncRecord>>(&bytes)
            {
                merged += self.merge_incoming(&incoming)?;
            }
        }
        Ok(merged)
    }

    /// Receives the peer's state batch, skipping handshake retransmits
    /// (T3 duplication) and opening the first valid ciphertext.
    fn receive_state(&self, wire: &mut impl SyncWire, keys: &RoundKeys) -> Result<usize> {
        let mut opened = None;
        for _ in 0..8 {
            match wire.receive() {
                Ok(WireFrame::Ciphertext { seq, payload }) => {
                    if let Ok(bytes) = keys.open(seq, &payload)
                        && let Ok(incoming) = serde_json::from_slice::<Vec<SyncRecord>>(&bytes)
                    {
                        opened = Some(self.merge_incoming(&incoming)?);
                        break;
                    }
                    // An undecryptable or unparseable duplicate: keep
                    // looking (T3), bounded by the frame window.
                }
                Ok(WireFrame::Hello { .. }) => {}
                Err(err) => return Err(err),
            }
        }
        opened.ok_or_else(|| anyhow::anyhow!("the sync round saw no valid state frame"))
    }
}

/// Parses a store row back into a typed record.
fn record_from_row(row: &StoredSyncRecord) -> Result<SyncRecord> {
    let category = SyncCategory::parse(&row.category)
        .ok_or_else(|| anyhow::anyhow!("unknown sync category {}", row.category))?;
    let clock: braid_model::sync::VectorClock =
        serde_json::from_str(&row.clock_json).context("decoding a sync record clock")?;
    let value: serde_json::Value =
        serde_json::from_str(&row.value).context("decoding a sync record value")?;
    Ok(SyncRecord {
        category,
        key: row.key.clone(),
        value,
        clock,
        device: row.device.clone(),
        updated_ms: row.updated_ms,
    })
}

/// Serializes a typed record into its store row.
#[must_use]
pub fn record_to_row(record: &SyncRecord) -> StoredSyncRecord {
    StoredSyncRecord {
        category: record.category.as_str().to_string(),
        key: record.key.clone(),
        value: serde_json::to_string(&record.value).unwrap_or_else(|_| "{}".to_string()),
        clock_json: serde_json::to_string(&record.clock).unwrap_or_else(|_| "{}".to_string()),
        device: record.device.clone(),
        updated_ms: record.updated_ms,
    }
}

/// The current wall clock in epoch ms (the pairing timestamp).
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(0)
        })
}
