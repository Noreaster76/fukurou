//! Small cryptographic helpers, all keyed by APP_SECRET_KEY (32 random bytes,
//! base64, kept in `fly secrets`). Separate keys for separate jobs are
//! derived from it, so one use can never be confused with another.

use anyhow::{Context, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::Aead,
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct Keys {
    /// For hashing sign-in codes before storing them.
    code_mac: [u8; 32],
    /// For encrypting secrets at rest (the Gmail refresh token).
    encryption: [u8; 32],
}

impl Keys {
    pub fn from_master(master: &[u8]) -> anyhow::Result<Self> {
        ensure!(master.len() >= 32, "APP_SECRET_KEY must be at least 32 bytes");
        Ok(Self { code_mac: derive(master, b"fukurou login-code mac"), encryption: derive(master, b"fukurou encryption") })
    }

    pub fn from_base64(master: &str) -> anyhow::Result<Self> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(master.trim())
            .context("APP_SECRET_KEY must be base64 (generate with: openssl rand -base64 32)")?;
        Self::from_master(&bytes)
    }

    /// A fresh random key (development and tests only; nothing encrypted
    /// with it survives a restart).
    pub fn random() -> Self {
        Self::from_master(&random_bytes::<32>()).expect("32 bytes")
    }

    /// Keyed hash of a sign-in code, bound to the code's database row so a
    /// hash can't be moved to another code.
    pub fn code_mac(&self, code_id: i64, code: &str) -> String {
        let mut mac = HmacSha256::new_from_slice(&self.code_mac).expect("any key length works");
        mac.update(&code_id.to_be_bytes());
        mac.update(code.as_bytes());
        hex(&mac.finalize().into_bytes())
    }

    /// Compare a submitted code with a stored hash in constant time (so the
    /// time taken leaks nothing about how close a guess was).
    pub fn code_matches(&self, code_id: i64, code: &str, stored: &str) -> bool {
        self.code_mac(code_id, code).as_bytes().ct_eq(stored.as_bytes()).into()
    }

    /// Encrypt with XChaCha20-Poly1305 (authenticated: tampering is
    /// detected). Output: base64url(nonce ‖ ciphertext).
    pub fn encrypt(&self, plaintext: &str) -> anyhow::Result<String> {
        let cipher = XChaCha20Poly1305::new((&self.encryption).into());
        let nonce_bytes = random_bytes::<24>();
        let nonce = XNonce::from(nonce_bytes);
        let ciphertext = cipher.encrypt(&nonce, plaintext.as_bytes()).map_err(|_| anyhow!("encryption failed"))?;
        let mut out = nonce_bytes.to_vec();
        out.extend(ciphertext);
        Ok(URL_SAFE_NO_PAD.encode(out))
    }

    pub fn decrypt(&self, encoded: &str) -> anyhow::Result<String> {
        let bytes = URL_SAFE_NO_PAD.decode(encoded).context("not base64")?;
        ensure!(bytes.len() > 24, "ciphertext too short");
        let (nonce, ciphertext) = bytes.split_at(24);
        let nonce = XNonce::try_from(nonce).map_err(|_| anyhow!("bad nonce"))?;
        let cipher = XChaCha20Poly1305::new((&self.encryption).into());
        let plaintext = cipher
            .decrypt(&nonce, ciphertext)
            .map_err(|_| anyhow!("decryption failed (wrong APP_SECRET_KEY, or tampered data)"))?;
        Ok(String::from_utf8(plaintext)?)
    }
}

fn derive(master: &[u8], label: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(master).expect("any key length works");
    mac.update(label);
    mac.finalize().into_bytes().into()
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).expect("the OS random number generator failed");
    buf
}

/// A uniformly random 6-digit code, e.g. "042917".
pub fn random_code() -> String {
    // Rejection sampling avoids the slight bias of `random % 1_000_000`.
    loop {
        let n = u32::from_be_bytes(random_bytes::<4>());
        if n < 4_294_000_000 {
            return format!("{:06}", n % 1_000_000);
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_round_trip_and_tamper_detection() {
        let keys = Keys::random();
        let sealed = keys.encrypt("refresh-token-123").unwrap();
        assert_eq!(keys.decrypt(&sealed).unwrap(), "refresh-token-123");
        assert!(Keys::random().decrypt(&sealed).is_err(), "other key must fail");
        let mut tampered = sealed.into_bytes();
        let last = tampered.len() - 1;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        assert!(keys.decrypt(&String::from_utf8(tampered).unwrap()).is_err());
    }

    #[test]
    fn code_macs_are_bound_to_the_code_row() {
        let keys = Keys::random();
        let stored = keys.code_mac(7, "123456");
        assert!(keys.code_matches(7, "123456", &stored));
        assert!(!keys.code_matches(7, "123457", &stored));
        assert!(!keys.code_matches(8, "123456", &stored));
    }

    #[test]
    fn codes_are_six_digits() {
        for _ in 0..1000 {
            let c = random_code();
            assert!(c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit()), "{c}");
        }
    }
}
