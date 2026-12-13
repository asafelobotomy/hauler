//! Packing the extension as a CRX3 file, signed with this machine's own key.
//!
//! A CRX3 file is `Cr24`, version 3, the header length, a `CrxFileHeader` protobuf and a zip of
//! the extension. The header holds the RSA public key, a SHA-256 PKCS#1 v1.5 signature and the
//! signed data (the extension id). RSA work is done by `openssl`, so no crypto crate is needed.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};

/// Makes an RSA key at `key` (owner-only) unless there is one.
pub fn ensure_key(key: &Path) -> anyhow::Result<()> {
    if key.exists() {
        return Ok(());
    }
    let out = Command::new("openssl")
        .args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out"])
        .arg(key)
        .stderr(Stdio::piped())
        .output()
        .context("can't run openssl")?;
    if !out.status.success() {
        bail!("openssl genpkey: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    std::fs::set_permissions(key, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(())
}

/// The public key of `key`, DER (SubjectPublicKeyInfo).
pub fn public_der(key: &Path) -> anyhow::Result<Vec<u8>> {
    let out = Command::new("openssl").args(["pkey", "-pubout", "-outform", "DER", "-in"]).arg(key).output()?;
    if !out.status.success() {
        bail!("openssl pkey: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

/// The extension id for a public key: its SHA-256's first 16 bytes, each nibble as a-p.
pub fn extension_id(public_der: &[u8]) -> String {
    Sha256::digest(public_der)[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

fn sign(key: &Path, data: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut child = Command::new("openssl")
        .args(["dgst", "-sha256", "-sign"])
        .arg(key)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().context("openssl stdin")?.write_all(data)?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("openssl dgst: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

/// A protobuf length-delimited field.
fn field(number: u32, bytes: &[u8], out: &mut Vec<u8>) {
    varint(u64::from(number) << 3 | 2, out);
    varint(bytes.len() as u64, out);
    out.extend_from_slice(bytes);
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// The CRX3 file for `zip`, signed with `key`.
pub fn pack(key: &Path, zip: &[u8]) -> anyhow::Result<Vec<u8>> {
    let public = public_der(key)?;
    let mut signed_data = Vec::new();
    field(1, &Sha256::digest(&public)[..16], &mut signed_data); // SignedData.crx_id
    let mut message = b"CRX3 SignedData\x00".to_vec();
    message.extend_from_slice(&(signed_data.len() as u32).to_le_bytes());
    message.extend_from_slice(&signed_data);
    message.extend_from_slice(zip);
    let signature = sign(key, &message)?;

    let mut proof = Vec::new();
    field(1, &public, &mut proof); // AsymmetricKeyProof.public_key
    field(2, &signature, &mut proof); // AsymmetricKeyProof.signature
    let mut header = Vec::new();
    field(2, &proof, &mut header); // CrxFileHeader.sha256_with_rsa
    field(10000, &signed_data, &mut header); // CrxFileHeader.signed_header_data

    let mut crx = b"Cr24".to_vec();
    crx.extend_from_slice(&3u32.to_le_bytes());
    crx.extend_from_slice(&(header.len() as u32).to_le_bytes());
    crx.extend_from_slice(&header);
    crx.extend_from_slice(zip);
    Ok(crx)
}

/// The regular files directly in `dir`, sorted by name, as (name, bytes).
pub fn dir_files(dir: &Path) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    let mut names: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names.into_iter().map(|n| Ok((n.clone(), std::fs::read(dir.join(&n))?))).collect()
}

/// A zip (stored, not compressed) of the regular files directly in `dir`, sorted by name.
pub fn zip_dir(dir: &Path) -> anyhow::Result<Vec<u8>> {
    Ok(zip(&dir_files(dir)?))
}

/// A zip (stored, not compressed) of `files`, in the order given.
pub fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let (crc, size, offset) = (crc32(data), data.len() as u32, out.len() as u32);
        // Local header: version 10, no flags, stored, time/date 0 (fixed, so builds repeat).
        out.extend_from_slice(&[0x50, 0x4b, 3, 4, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        for v in [crc, size, size] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(&[0x50, 0x4b, 1, 2, 20, 3, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        for v in [crc, size, size] {
            central.extend_from_slice(&v.to_le_bytes());
        }
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 8]); // extra, comment, disk, internal attributes
        central.extend_from_slice(&(0o100644u32 << 16).to_le_bytes()); // external: -rw-r--r--
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let (start, count) = (out.len() as u32, files.len() as u16);
    out.extend_from_slice(&central);
    out.extend_from_slice(&[0x50, 0x4b, 5, 6, 0, 0, 0, 0]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn id_is_sixteen_bytes_as_a_to_p() {
        let id = extension_id(b"key");
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|c| (b'a'..=b'p').contains(&c)));
    }

    #[test]
    fn field_ten_thousand_uses_a_three_byte_tag() {
        let mut out = Vec::new();
        field(10000, b"x", &mut out);
        assert_eq!(out, [0x82, 0xf1, 0x04, 1, b'x']);
    }
}
