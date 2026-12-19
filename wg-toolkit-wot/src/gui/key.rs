//! The login app's key pair: the private key the login app decrypts the clients' login
//! requests with, `--priv-key-path`, and its public key, which the client mod encrypts
//! them with, given in its server list. Generated once by the window, and kept in its
//! storage folder.

use std::path::{Path, PathBuf};
use std::fs;

use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::{RsaPrivateKey, RsaPublicKey};


/// The window's storage folder's name, as eframe names it after the app's id.
const STORAGE_APP_ID: &str = "wg-toolkit-wot";
/// The private key's file, in PKCS#8 PEM, as the login app reads it.
const PRIVATE_KEY_FILE: &str = "loginapp.key";
/// The public key's file, in PEM, as the client mod takes it.
const PUBLIC_KEY_FILE: &str = "loginapp.pubkey";
/// The size of the key, in bits. Our choice, the usual size of RSA keys.
const KEY_BITS: usize = 2048;


/// The login app's key pair, in its files.
#[derive(Debug, Clone)]
pub struct LoginKey {
    /// The private key's file.
    private_key_path: PathBuf,
    /// The public key, in PEM.
    public_key: String,
}

impl LoginKey {

    /// The key pair the window generated, if it did and its files can be read.
    pub fn load() -> Option<Self> {

        let dir = key_dir()?;
        let private_key_path = dir.join(PRIVATE_KEY_FILE);
        let public_key = fs::read_to_string(dir.join(PUBLIC_KEY_FILE)).ok()?;

        Some(Self { private_key_path, public_key }).filter(|_| dir.join(PRIVATE_KEY_FILE).is_file())

    }

    /// Generate a new key pair, in place of the window's, and write its files. It takes
    /// a few seconds, longer in debug builds.
    pub fn generate() -> Result<Self, String> {

        let dir = key_dir().ok_or("Failed to find the launcher's storage folder")?;
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;

        let private_key = RsaPrivateKey::new(&mut rand::thread_rng(), KEY_BITS)
            .map_err(|e| format!("Failed to generate the key: {e}"))?;
        let private_pem = private_key.to_pkcs8_pem(LineEnding::LF)
            .map_err(|e| format!("Failed to encode the private key: {e}"))?;
        let public_key = RsaPublicKey::from(&private_key).to_public_key_pem(LineEnding::LF)
            .map_err(|e| format!("Failed to encode the public key: {e}"))?;

        let private_key_path = dir.join(PRIVATE_KEY_FILE);
        write(&private_key_path, private_pem.as_bytes())?;
        write(&dir.join(PUBLIC_KEY_FILE), public_key.as_bytes())?;

        Ok(Self { private_key_path, public_key })

    }

    /// The private key's file.
    pub fn private_key_path(&self) -> &Path {
        &self.private_key_path
    }

    /// The public key, in PEM.
    pub fn public_key(&self) -> &str {
        &self.public_key
    }

}

/// The folder the key pair is kept in, the window's storage folder.
fn key_dir() -> Option<PathBuf> {
    eframe::storage_dir(STORAGE_APP_ID)
}

/// Write a file, failing with a message saying which.
fn write(path: &Path, content: &[u8]) -> Result<(), String> {
    fs::write(path, content).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}


#[cfg(test)]
mod tests {

    use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};

    use super::*;

    #[test]
    fn generated_key_decodes() {

        let private_key = RsaPrivateKey::new(&mut rand::thread_rng(), 1024).unwrap();
        let private_pem = private_key.to_pkcs8_pem(LineEnding::LF).unwrap();
        let public_pem = RsaPublicKey::from(&private_key).to_public_key_pem(LineEnding::LF).unwrap();

        assert_eq!(RsaPrivateKey::from_pkcs8_pem(&private_pem).unwrap(), private_key);
        assert!(public_pem.starts_with("-----BEGIN PUBLIC KEY-----"));
        assert_eq!(RsaPublicKey::from_public_key_pem(&public_pem).unwrap(), RsaPublicKey::from(&private_key));

    }

}
