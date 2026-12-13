//! M207 pairing (`docs/milestones/M207.md` T1): the short-code →
//! pre-shared-secret derivation and the Ed25519 device identity the
//! handshake authenticates.
//!
//! The pairing short code is the bootstrap secret both Macs hold after
//! the operator types it on each device. [`PairingSecret`] derives the
//! 32-byte PSK from the code with HKDF-SHA256 (salted with the product
//! string) and zeroizes on drop. Every handshake frame is signed with
//! the device's Ed25519 identity key over a transcript that binds the
//! PSK digest — so only peers that hold the same short code *and* whose
//! identity key is in the receiver's paired-device registry complete a
//! round (A2: encrypted traffic only to paired peers).

use anyhow::Result;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// The product string salt for the pairing KDF.
pub const PAIRING_KDF_SALT: &[u8] = b"context-braid-sync-v1";

/// The handshake transcript domain separator.
pub const HANDSHAKE_DOMAIN: &[u8] = b"context-braid-sync-hello-v1";

/// The 32-byte pre-shared secret derived from the pairing short code
/// (zeroized on drop). `Clone` gives each engine its own handle of the
/// same operator-typed code.
#[derive(Clone)]
pub struct PairingSecret {
    psk: Zeroizing<[u8; 32]>,
}

impl PairingSecret {
    /// Derives the PSK from the operator-typed short code (T1: "pairing
    /// via QR/short code"). The code itself is never stored.
    #[must_use]
    pub fn from_code(code: &str) -> Self {
        let mut psk = Zeroizing::new([0_u8; 32]);
        // extract() fills the whole OKM; the psk buffer is zeroized on
        // drop (the short code is short — the KDF stretches it).
        let hk = Hkdf::<Sha256>::new(Some(PAIRING_KDF_SALT), code.as_bytes());
        let _ = hk.expand(b"pairing-psk", &mut (*psk)[..]);
        Self { psk }
    }

    /// The raw PSK bytes (only for KDF inputs, never for logging).
    #[must_use]
    pub fn bytes(&self) -> &[u8; 32] {
        &self.psk
    }

    /// The transcript binding: the PSK digest every Hello signature
    /// commits to (A2: a peer holding a different short code signs a
    /// different digest and the receiver's verify fails).
    #[must_use]
    pub fn transcript_digest(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(HANDSHAKE_DOMAIN);
        hasher.update(self.psk.as_slice());
        hasher.finalize().into()
    }
}

/// One Mac's sync identity (T1): the Ed25519 keypair and the stable
/// device id derived from the public key.
pub struct DeviceIdentity {
    name: String,
    signing: SigningKey,
    device_id: String,
}

impl DeviceIdentity {
    /// Generates a fresh identity from OS randomness (`/dev/urandom` —
    /// the daemon's platforms are Unix; no additional RNG crate).
    ///
    /// # Errors
    ///
    /// Returns an error when the OS entropy source is unreadable.
    pub fn generate(name: &str) -> Result<Self> {
        let mut seed = Zeroizing::new([0_u8; 32]);
        std::fs::File::open("/dev/urandom")?.read_exact(&mut (*seed)[..])?;
        let signing = SigningKey::from_bytes(&seed);
        Ok(Self::from_key(name, signing))
    }

    /// Builds an identity around an existing signing key (test seam).
    #[must_use]
    pub fn from_key(name: &str, signing: SigningKey) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(signing.verifying_key().as_bytes());
        let digest = hasher.finalize();
        let device_id = digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Self {
            name: name.to_string(),
            signing,
            device_id,
        }
    }

    /// The stable device id (16 hex chars of the pubkey digest).
    #[must_use]
    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// The operator-facing device name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The public key bytes (the trust registry row's `pubkey`).
    #[must_use]
    pub fn pubkey(&self) -> [u8; 32] {
        *self.signing.verifying_key().as_bytes()
    }

    /// Signs `message` with the identity key (the handshake signature).
    #[must_use]
    pub fn sign(&self, message: &[u8]) -> Signature {
        self.signing.sign(message)
    }

    /// Verifies `signature` over `message` against the identity key.
    ///
    /// # Errors
    ///
    /// Returns an error when the signature does not verify.
    pub fn verify(
        pubkey_bytes: &[u8],
        message: &[u8],
        signature: &Signature,
    ) -> Result<()> {
        let bytes: [u8; 32] = pubkey_bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("sync device pubkey must be 32 bytes"))?;
        let verifying = VerifyingKey::from_bytes(&bytes)
            .map_err(|err| anyhow::anyhow!("invalid sync device pubkey: {err}"))?;
        verifying
            .verify(message, signature)
            .map_err(|err| anyhow::anyhow!("sync handshake signature invalid: {err}"))
    }
}

use std::io::Read as _;

/// The transcript a device signs for one handshake: domain separator ‖
/// own device id ‖ own pubkey ‖ the PSK digest. The receiver re-derives
/// it from its registry row + its own PSK — a peer with a different
/// short code or an unregistered key cannot produce a valid signature.
#[must_use]
pub fn handshake_message(
    device_id: &str,
    pubkey: &[u8; 32],
    psk_digest: &[u8; 32],
) -> Vec<u8> {
    let mut message = Vec::with_capacity(HANDSHAKE_DOMAIN.len() + device_id.len() + 64);
    message.extend_from_slice(HANDSHAKE_DOMAIN);
    message.extend_from_slice(device_id.as_bytes());
    message.extend_from_slice(pubkey);
    message.extend_from_slice(psk_digest);
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_secret_binds_the_code() {
        let a = PairingSecret::from_code("482913");
        let same = PairingSecret::from_code("482913");
        let other = PairingSecret::from_code("000000");
        assert_eq!(a.bytes(), same.bytes(), "same code, same PSK");
        assert_ne!(a.bytes(), other.bytes(), "different code, different PSK");
        assert_ne!(
            a.transcript_digest(),
            other.transcript_digest(),
            "the transcript digest commits to the PSK (A2)"
        );
    }

    #[test]
    fn identity_roundtrip_sign_and_verify() -> Result<()> {
        let identity = DeviceIdentity::generate("studio")?;
        let message = handshake_message(identity.device_id(), &identity.pubkey(), &[7_u8; 32]);
        let signature = identity.sign(&message);
        DeviceIdentity::verify(&identity.pubkey(), &message, &signature)?;

        let tampered: [u8; 32] = {
            let mut bytes = identity.pubkey();
            bytes[0] ^= 0xff;
            bytes
        };
        assert!(
            DeviceIdentity::verify(&tampered, &message, &signature).is_err(),
            "a foreign key cannot verify the handshake signature"
        );
        Ok(())
    }

    #[test]
    fn device_id_derives_from_the_pubkey_digest() -> Result<()> {
        let identity = DeviceIdentity::generate("laptop")?;
        assert_eq!(identity.device_id().len(), 16, "8 bytes hex");
        let same_key = DeviceIdentity::from_key(
            "laptop",
            SigningKey::from_bytes(&Seed::from(identity.pubkey())),
        );
        assert_eq!(identity.device_id(), same_key.device_id());
        Ok(())
    }

    /// A 32-byte seed type local to the test (the pubkey digest doubles
    /// as a deterministic seed for the stability assertion).
    struct Seed([u8; 32]);

    impl From<[u8; 32]> for Seed {
        fn from(bytes: [u8; 32]) -> Self {
            Self(bytes)
        }
    }
}
