use super::OsAccounts;
use crate::{account_hash, files, storage};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, AeadCore, OsRng, Payload, rand_core::RngCore},
};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use swu_core::SwuError;
use zeroize::Zeroizing;

const SECRET_TOOL: &str = "/usr/bin/secret-tool";

fn key_from_env() -> Result<Option<Zeroizing<Vec<u8>>>, SwuError> {
    let Some(raw) = std::env::var_os("SWU_VAULT_KEY") else {
        return Ok(None);
    };
    let raw = Zeroizing::new(raw.into_string().map_err(|_| storage())?);
    let key = Zeroizing::new(hex::decode(raw.as_bytes()).map_err(|_| storage())?);
    if key.len() != 32 {
        return Err(storage());
    }
    Ok(Some(key))
}

fn file_cipher(
    dir: &Path,
    supplied: Option<Zeroizing<Vec<u8>>>,
    create: bool,
) -> Result<XChaCha20Poly1305, SwuError> {
    let key = if let Some(k) = supplied {
        k
    } else {
        let path = dir.join("account.key");
        match files::read(&path)? {
            Some(key) => key,
            None if create => {
                let mut key = Zeroizing::new(vec![0; 32]);
                OsRng.try_fill_bytes(&mut key).map_err(|_| storage())?;
                files::write(&path, &key)?;
                key
            }
            None => return Err(storage()),
        }
    };
    XChaCha20Poly1305::new_from_slice(&key).map_err(|_| storage())
}

fn native_available() -> bool {
    Path::new(SECRET_TOOL).is_file() && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
}

impl OsAccounts {
    pub(super) fn load_bytes(&self, profile: &str) -> Result<Option<Zeroizing<Vec<u8>>>, SwuError> {
        let dir = self.store.dir(profile)?;
        let external_key = key_from_env()?;
        if let Some(data) = files::read(&dir.join("account.enc"))? {
            let cipher = file_cipher(&dir, external_key, false)?;
            let (nonce, ct) = data.split_at_checked(24).ok_or_else(storage)?;
            let plain = cipher
                .decrypt(
                    XNonce::from_slice(nonce),
                    Payload {
                        msg: ct,
                        aad: profile.as_bytes(),
                    },
                )
                .map_err(|_| storage())?;
            return Ok(Some(Zeroizing::new(plain)));
        }
        if external_key.is_some() || !native_available() {
            return Ok(None);
        }
        let output = Command::new(SECRET_TOOL)
            .args([
                "lookup",
                "application",
                "swu-cli",
                "account",
                &account_hash(profile),
            ])
            .stdin(Stdio::null())
            .output()
            .map_err(|_| storage())?;
        if output.status.success() {
            Ok(Some(Zeroizing::new(output.stdout)))
        } else if output.status.code() == Some(1) && output.stderr.is_empty() {
            Ok(None)
        } else {
            Err(storage())
        }
    }

    pub(super) fn save_bytes(&self, profile: &str, plain: &str) -> Result<(), SwuError> {
        let dir = self.store.dir(profile)?;
        let _guard = files::lock(&dir.join("account.lock"), true)?;
        let path = dir.join("account.enc");
        let exists = files::read(&path)?.is_some();
        let external_key = key_from_env()?;
        if !exists && external_key.is_none() && native_available() {
            return store_in_keyring(profile, plain);
        }
        let cipher = file_cipher(&dir, external_key, !exists)?;
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let mut data = nonce.to_vec();
        data.extend(
            cipher
                .encrypt(
                    &nonce,
                    Payload {
                        msg: plain.as_bytes(),
                        aad: profile.as_bytes(),
                    },
                )
                .map_err(|_| storage())?,
        );
        files::write(&path, &data)
    }
}

fn store_in_keyring(profile: &str, plain: &str) -> Result<(), SwuError> {
    let mut child = Command::new(SECRET_TOOL)
        .args([
            "store",
            "--label=swu-cli",
            "application",
            "swu-cli",
            "account",
            &account_hash(profile),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| storage())?;
    let wrote = child
        .stdin
        .take()
        .ok_or_else(storage)?
        .write_all(plain.as_bytes());
    let status = child.wait().map_err(|_| storage())?;
    if wrote.is_err() || !status.success() {
        return Err(storage());
    }
    Ok(())
}
