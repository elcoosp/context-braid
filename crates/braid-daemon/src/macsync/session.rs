//! M207 session channel (`docs/milestones/M207.md` T1): the per-round
//! `ChaCha20Poly1305` channel derived from the pairing PSK.
//!
//! Both Macs derive the same two direction keys from the PSK and the
//! round's handshake transcript (HKDF-SHA256), so a peer holding a
//! different short code derives different keys and every ciphertext
//! frame fails the AEAD open (A2). Nonces are direction-split and
//! sequence-counted — never reused within a key.

use crate::macsync::pairing::PairingSecret;
use anyhow::{Context, Result};
use chacha20poly1305::{
    ChaCha20Poly1305, Key, Nonce,
    aead::{Aead, KeyInit, Payload},
};

/// The derived direction keys for one exchange (initiator → responder
/// and responder → initiator).
pub struct RoundKeys {
    /// The key for frames this side *sends*.
    outbound: ChaCha20Poly1305,
    /// The key for frames this side *receives*.
    inbound: ChaCha20Poly1305,
}

impl RoundKeys {
    /// Derives the direction keys for `role` from the PSK and the two
    /// device ids (the transcript binding: different peers or a
    /// different short code derive different keys, A2).
    #[must_use]
    pub fn derive(secret: &PairingSecret, initiator_id: &str, responder_id: &str) -> Self {
        let mut okm = [0_u8; 64];
        let salt = salted(&[initiator_id.as_bytes(), responder_id.as_bytes()]);
        let hk = HkdfSha256::<Sha256>::new(Some(secret.transcript_digest().as_slice()), &salt);
        let _ = hk.expand(b"cb-sync-session-v1", &mut okm);
        let (to_responder, to_initiator) = okm.split_at(32);
        let mut outbound = [0_u8; 32];
        outbound.copy_from_slice(to_responder);
        let mut inbound = [0_u8; 32];
        inbound.copy_from_slice(to_initiator);
        Self {
            outbound: cipher(&outbound),
            inbound: cipher(&inbound),
        }
    }

    /// The keys for the responder side (directions swapped).
    #[must_use]
    pub fn derive_responder(
        secret: &PairingSecret,
        initiator_id: &str,
        responder_id: &str,
    ) -> Self {
        let initiator_keys = Self::derive(secret, initiator_id, responder_id);
        Self {
            outbound: initiator_keys.inbound,
            inbound: initiator_keys.outbound,
        }
    }

    /// Encrypts `plaintext` at `seq` (AAD binds the sequence number).
    ///
    /// # Errors
    ///
    /// Returns an error when the AEAD seal fails (a programming bug —
    /// `ChaCha20Poly1305` sealing of a bounded payload cannot fail).
    pub fn seal(&self, seq: u64, plaintext: &[u8]) -> Result<Vec<u8>> {
        self.outbound
            .encrypt(
                &nonce(seq),
                Payload {
                    msg: plaintext,
                    aad: &seq.to_be_bytes(),
                },
            )
            .map_err(|err| anyhow::anyhow!("sync session seal failed: {err}"))
            .context("sealing a sync session frame")
    }

    /// Opens a frame at `seq` (A2: a wrong-key peer's frames fail here).
    ///
    /// # Errors
    ///
    /// Returns an error when the AEAD open fails (wrong key, tampered
    /// or replayed-with-mismatched-seq frame).
    pub fn open(&self, seq: u64, ciphertext: &[u8]) -> Result<Vec<u8>> {
        self.inbound
            .decrypt(
                &nonce(seq),
                Payload {
                    msg: ciphertext,
                    aad: &seq.to_be_bytes(),
                },
            )
            .map_err(|err| anyhow::anyhow!("sync session open failed: {err}"))
            .context("opening a sync session frame")
    }
}

use hkdf::Hkdf as HkdfSha256;
use sha2::Sha256;

/// `Hkdf::<Sha256>` alias (import placement keeps the doc comments up
/// top).
/// Concatenates the device ids as the KDF salt.
fn salted(parts: &[&[u8]]) -> Vec<u8> {
    let mut salt = Vec::new();
    for part in parts {
        salt.extend_from_slice(part);
    }
    salt
}

/// Builds the `ChaCha20Poly1305` cipher from raw key bytes.
fn cipher(key: &[u8; 32]) -> ChaCha20Poly1305 {
    ChaCha20Poly1305::new(&Key::from(*key))
}

/// The 12-byte nonce for `seq` (4 zero bytes + big-endian sequence —
/// unique per direction, never reused).
fn nonce(seq: u64) -> Nonce {
    let mut bytes = [0_u8; 12];
    bytes[4..].copy_from_slice(&seq.to_be_bytes());
    Nonce::from(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macsync::pairing::PairingSecret;

    #[test]
    fn direction_keys_are_deterministic_and_psks_bound() {
        let secret = PairingSecret::from_code("482913");
        let other = PairingSecret::from_code("000000");
        let a = RoundKeys::derive(&secret, "a", "b");
        let b = RoundKeys::derive_responder(&secret, "a", "b");
        let frame = a.seal(1, b"hello").expect("seal");
        let opened = b.open(1, &frame).expect("open");
        assert_eq!(
            opened, b"hello",
            "the responder opens the initiator's frame"
        );

        let wrong = RoundKeys::derive(&other, "a", "b");
        assert!(
            wrong.open(1, &frame).is_err(),
            "A2: a different short code derives different keys — the frame fails to open"
        );
        assert!(
            a.open(2, &frame).is_err(),
            "the AAD binds the sequence: a replayed frame at another seq fails"
        );
    }
}
