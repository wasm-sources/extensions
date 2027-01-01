use super::{Result, error};
use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, KeyInit},
};
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use crypto_secretbox::XSalsa20Poly1305;
use hmac::{Hmac, Mac};
use p256::{PublicKey, SecretKey, ecdh::diffie_hellman, elliptic_curve::sec1::ToEncodedPoint};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const LABEL: &str = "dilar.response.ecies.v17";

#[derive(Deserialize)]
pub(crate) struct Envelope {
    v: i32,
    e: i32,
    epk: String,
    iv: String,
    ct: String,
    tag: String,
}
#[derive(Deserialize)]
pub(crate) struct EncryptedAssets {
    e: i32,
    s: String,
    iv: String,
    ct: String,
    tag: String,
}

fn decode(s: &str) -> Result<Vec<u8>> {
    if s.ends_with('=') {
        URL_SAFE.decode(s)
    } else {
        URL_SAFE_NO_PAD.decode(s)
    }
    .map_err(error)
}
fn mac(key: &[u8], data: &[u8]) -> Result<[u8; 32]> {
    let mut h = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key).map_err(error)?;
    h.update(data);
    Ok(h.finalize().into_bytes().into())
}
fn hkdf<const N: usize>(secret: &[u8], salt: &[u8], info: &[u8]) -> Result<[u8; N]> {
    let prk = mac(salt, secret)?;
    let mut output = [0; N];
    let mut previous = Vec::new();
    for (index, chunk) in output.chunks_mut(32).enumerate() {
        previous.extend_from_slice(info);
        previous.push(u8::try_from(index + 1).map_err(error)?);
        previous = mac(&prk, &previous)?.to_vec();
        for (dest, &byte) in chunk.iter_mut().zip(&previous) {
            *dest = byte;
        }
    }
    Ok(output)
}

fn framed(bytes: &[u8]) -> Result<Vec<u8>> {
    let len = u16::try_from(bytes.len()).map_err(error)?;
    Ok([len.to_be_bytes().as_slice(), bytes].concat())
}

fn material(
    secret: &SecretKey,
    server: &[u8],
    client: &[u8],
    iv: &[u8],
    epoch: i32,
) -> Result<[u8; 56]> {
    let public = PublicKey::from_sec1_bytes(server).map_err(error)?;
    let shared = diffie_hellman(secret.to_nonzero_scalar(), public.as_affine());
    let salt = mac(&[server, client].concat(), &framed(iv)?)?;
    let mut digest = Sha256::new();
    for field in [
        LABEL.as_bytes(),
        b"17",
        epoch.to_string().as_bytes(),
        server,
        iv,
    ] {
        digest.update(framed(field)?);
    }
    let info = format!(
        "{LABEL}|{epoch}|{}",
        URL_SAFE_NO_PAD.encode(digest.finalize())
    );
    hkdf(shared.raw_secret_bytes(), &salt, info.as_bytes())
}

pub(crate) struct ResponseCrypto(pub SecretKey);
impl ResponseCrypto {
    pub(crate) fn new() -> Self {
        Self(SecretKey::random(&mut rand::rngs::OsRng))
    }
    pub(crate) fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0.public_key().to_encoded_point(false))
    }
    pub(crate) fn decrypt(&self, env: &Envelope) -> Result<Vec<u8>> {
        if env.v != 17 {
            return Err(error(format!(
                "إصدار تشفير غير مدعوم ({})، حدّث الإضافة",
                env.v
            )));
        }
        let server = decode(&env.epk)?;
        let client = self.0.public_key().to_encoded_point(false);
        let key = material(
            &self.0,
            &server,
            client.as_bytes(),
            &decode(&env.iv)?,
            env.e,
        )?;
        let tag = decode(&env.tag)?;
        if tag.len() != 16 {
            return Err(error("Invalid response tag"));
        }
        XSalsa20Poly1305::new_from_slice(&key[..32])
            .map_err(error)?
            .decrypt(
                (&key[32..]).into(),
                [tag, decode(&env.ct)?].concat().as_slice(),
            )
            .map_err(error)
    }
}
pub(crate) fn decrypt_assets(
    assets: &EncryptedAssets,
    token: &str,
    media: &str,
) -> Result<Vec<u8>> {
    let key = hkdf::<32>(
        format!("{token}|{media}").as_bytes(),
        &decode(&assets.s)?,
        format!("dilar.media.payload.v1|{}", assets.e).as_bytes(),
    )?;
    let iv: [u8; 12] = decode(&assets.iv)?
        .try_into()
        .map_err(|_error| error("Invalid media nonce"))?;
    let tag = decode(&assets.tag)?;
    if tag.len() != 16 {
        return Err(error("Invalid media tag"));
    }
    Aes256Gcm::new(&key.into())
        .decrypt(&iv.into(), [decode(&assets.ct)?, tag].concat().as_slice())
        .map_err(error)
}
