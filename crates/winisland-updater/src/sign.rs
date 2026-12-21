// Modified by MOSS-dev-code, 2026-12;
use std::fs;
use std::io::Write;

use ed25519_dalek::{Signer, SigningKey};

use crate::args::SignArgs;
use crate::crypto::{hex_decode_array, hex_encode};
use crate::fsutil;

pub fn run(args: &SignArgs) -> u8 {
    match sign(args) {
        Ok(()) => 0,
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "WinIslandUpdater: {message}");
            1
        }
    }
}

fn sign(args: &SignArgs) -> Result<(), &'static str> {
    // The detached signature covers the manifest file's exact bytes, so the
    // published manifest must be byte-for-byte what was signed here.
    let manifest = fs::read(&args.manifest).map_err(|_| "无法读取清单文件")?;
    let key_text = fs::read_to_string(&args.key_file).map_err(|_| "无法读取签名私钥文件")?;
    let seed = hex_decode_array::<32>(key_text.trim()).ok_or("签名私钥文件无效")?;
    let signing_key = SigningKey::from_bytes(&seed);
    let signature = signing_key.sign(&manifest);
    let signature_hex = hex_encode(&signature.to_bytes());
    fsutil::atomic_write(&args.output, signature_hex.as_bytes(), false)
        .map_err(|_| "无法写入签名文件")?;
    Ok(())
}
