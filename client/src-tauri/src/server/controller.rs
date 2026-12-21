//! Per-controller approval for desktop sharing. The ordinary PIN/token and
//! network policy are checked before either challenge or open reaches this module.
//! A controller ID alone is untrusted. Only the public part of the identity
//! leaves this computer. Approval is scoped to a single fresh share UUID.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use parking_lot::Mutex;
use ring::{
    rand::SystemRandom,
    signature::{self, Ed25519KeyPair, KeyPair},
};
use std::{
    fs,
    io::Write,
    sync::OnceLock,
    time::{Duration, Instant},
};
use uuid::Uuid;

static IDENTITY: OnceLock<Option<Ed25519KeyPair>> = OnceLock::new();

fn identity() -> Option<&'static Ed25519KeyPair> {
    IDENTITY
        .get_or_init(|| {
            let path = lingkong_core::config::app_data_dir().join("desktop-identity.pk8");
            if !path.exists() {
                let bytes = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).ok()?;
                let mut opts = fs::OpenOptions::new();
                opts.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                let mut file = opts.open(&path).ok()?;
                file.write_all(bytes.as_ref()).ok()?;
                file.sync_all().ok()?;
            }
            Ed25519KeyPair::from_pkcs8(&fs::read(path).ok()?).ok()
        })
        .as_ref()
}

pub(super) fn public_code(device: &str) -> Option<String> {
    Some(format!(
        "{device}.{}",
        B64.encode(identity()?.public_key().as_ref())
    ))
}

pub(super) fn parse(code: &str) -> Option<(&str, [u8; 32])> {
    let (device, encoded) = code.split_once('.')?;
    let bytes = device.as_bytes();
    if bytes.len() != 10
        || !device.starts_with("LK-")
        || bytes[6] != b'-'
        || !bytes[3..6]
            .iter()
            .chain(&bytes[7..])
            .all(u8::is_ascii_digit)
        || encoded.len() != 43
    {
        return None;
    }
    let pk = B64.decode(encoded).ok()?.try_into().ok()?;
    Some((device, pk))
}

fn challenge_bytes(
    controller: &str,
    host: &str,
    session: Uuid,
    nonce: Uuid,
    background: bool,
) -> Vec<u8> {
    serde_json::to_vec(&(
        if background {
            "lingkong/desktop/mcp/1"
        } else {
            "lingkong/desktop/open/1"
        },
        controller,
        host,
        session,
        nonce,
    ))
    .unwrap()
}

pub(super) fn sign(
    controller: &str,
    host: &str,
    session: Uuid,
    nonce: Uuid,
    background: bool,
) -> Option<String> {
    let signature = identity()?.sign(&challenge_bytes(
        controller, host, session, nonce, background,
    ));
    Some(B64.encode(signature.as_ref()))
}

struct Challenge {
    issued: Instant,
    session: Uuid,
    nonce: Uuid,
    controller: String,
}

#[derive(Default)]
pub(super) struct Approval(Mutex<Option<Challenge>>);
impl Approval {
    pub(super) fn clear(&self) {
        *self.0.lock() = None;
    }

    pub(super) fn issue(&self, trusted: &str, caller: &str, session: Uuid) -> Option<Uuid> {
        if caller != parse(trusted)?.0 || session.is_nil() {
            return None;
        }
        let nonce = Uuid::new_v4();
        *self.0.lock() = Some(Challenge {
            issued: Instant::now(),
            session,
            nonce,
            controller: trusted.to_owned(),
        });
        Some(nonce)
    }

    pub(super) fn verify(
        &self,
        trusted: &str,
        caller: &str,
        host: &str,
        session: Uuid,
        proof: Option<&str>,
        background: bool,
    ) -> bool {
        let Some((controller, pk)) = parse(trusted) else {
            return false;
        };
        if controller != caller {
            return false;
        }
        let Some(proof) = proof
            .filter(|s| s.len() == 86)
            .and_then(|s| B64.decode(s).ok())
        else {
            return false;
        };
        let Some(c) = self.0.lock().take_if(|c| c.session == session) else {
            return false;
        };
        c.issued.elapsed() < Duration::from_secs(15)
            && c.controller == trusted
            && signature::UnparsedPublicKey::new(&signature::ED25519, pk)
                .verify(
                    &challenge_bytes(caller, host, session, c.nonce, background),
                    &proof,
                )
                .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_enrolled_key_can_approve_one_new_session() {
        let k = Ed25519KeyPair::from_pkcs8(
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        let label = "LK-123-456";
        let host = "LK-654-321";
        let code = format!("{label}.{}", B64.encode(k.public_key().as_ref()));
        let gate = Approval::default();
        let id = Uuid::new_v4();
        let sign = |n| B64.encode(k.sign(&challenge_bytes(label, host, id, n, false)).as_ref());
        assert!(gate.issue("", label, id).is_none());
        assert!(gate.issue(&code, host, id).is_none());
        assert!(parse("LK-123-456.invalid").is_none());
        let proof = sign(gate.issue(&code, label, id).unwrap());
        assert!(!gate.verify(&code, label, host, id, None, false));
        assert!(!gate.verify(&code, label, host, Uuid::new_v4(), Some(&proof), false));
        assert!(gate.verify(&code, label, host, id, Some(&proof), false));
        assert!(!gate.verify(&code, label, host, id, Some(&proof), false));
        let _ = gate.issue(&code, label, id).unwrap();
        assert!(!gate.verify(&code, label, host, id, Some(&proof), false));
        let proof = sign(gate.issue(&code, label, id).unwrap());
        gate.0.lock().as_mut().unwrap().issued -= Duration::from_secs(16);
        assert!(!gate.verify(&code, label, host, id, Some(&proof), false));
        let proof = sign(gate.issue(&code, label, id).unwrap());
        assert!(!gate.verify(&code, label, host, id, Some(&proof), true));
        let n = gate.issue(&code, label, id).unwrap();
        let proof = B64.encode(k.sign(&challenge_bytes(label, host, id, n, true)).as_ref());
        assert!(gate.verify(&code, label, host, id, Some(&proof), true));
        let proof = sign(gate.issue(&code, label, id).unwrap());
        gate.clear();
        assert!(!gate.verify(&code, label, host, id, Some(&proof), false));
    }
}
