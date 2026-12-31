use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{
    EcdsaKeyPair, KeyPair, UnparsedPublicKey, ECDSA_P256_SHA256_FIXED,
    ECDSA_P256_SHA256_FIXED_SIGNING,
};
use serde::{Deserialize, Serialize};
use url::Url;

use super::T3Error;

pub const DPOP_TYP: &str = "dpop+jwt";
pub const DPOP_ALG: &str = "ES256";
pub const DPOP_MAX_CLOCK_SKEW_SECS: i64 = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DpopPublicJwk {
    pub crv: String,
    pub kty: String,
    pub x: String,
    pub y: String,
}

impl DpopPublicJwk {
    pub fn canonical_json(&self) -> String {
        format!(
            "{{\"crv\":\"{}\",\"kty\":\"{}\",\"x\":\"{}\",\"y\":\"{}\"}}",
            self.crv, self.kty, self.x, self.y
        )
    }

    pub fn thumbprint(&self) -> String {
        let canonical = self.canonical_json();
        let hash = digest(&SHA256, canonical.as_bytes());
        URL_SAFE_NO_PAD.encode(hash.as_ref())
    }

    pub fn sec1_uncompressed(&self) -> Result<Vec<u8>, T3Error> {
        if self.kty != "EC" || self.crv != "P-256" {
            return Err(T3Error::Crypto("jwk must be EC P-256".into()));
        }
        let x = URL_SAFE_NO_PAD
            .decode(&self.x)
            .map_err(|e| T3Error::Crypto(format!("invalid jwk x: {e}")))?;
        let y = URL_SAFE_NO_PAD
            .decode(&self.y)
            .map_err(|e| T3Error::Crypto(format!("invalid jwk y: {e}")))?;
        if x.len() != 32 || y.len() != 32 {
            return Err(T3Error::Crypto("invalid P-256 coordinate length".into()));
        }
        let mut out = Vec::with_capacity(65);
        out.push(0x04);
        out.extend_from_slice(&x);
        out.extend_from_slice(&y);
        Ok(out)
    }
}

#[derive(Serialize, Deserialize)]
struct DpopHeader {
    alg: String,
    jwk: DpopPublicJwk,
    typ: String,
}

#[derive(Serialize, Deserialize)]
struct DpopClaims {
    #[serde(skip_serializing_if = "Option::is_none")]
    ath: Option<String>,
    htm: String,
    htu: String,
    iat: i64,
    jti: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedDpopProof {
    pub thumbprint: String,
    pub jwk: DpopPublicJwk,
    pub htm: String,
    pub htu: String,
    pub iat: i64,
    pub jti: String,
    pub ath: Option<String>,
}

pub struct DpopKeyPair {
    pkcs8: Vec<u8>,
    keypair: EcdsaKeyPair,
    public_jwk: DpopPublicJwk,
    thumbprint: String,
}

impl fmt::Debug for DpopKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DpopKeyPair")
            .field("thumbprint", &self.thumbprint)
            .field("pkcs8", &"[redacted]")
            .finish()
    }
}

impl Clone for DpopKeyPair {
    fn clone(&self) -> Self {
        Self::from_pkcs8(&self.pkcs8).expect("valid pkcs8 keypair")
    }
}

impl DpopKeyPair {
    pub fn generate() -> Result<Self, T3Error> {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|_| T3Error::Crypto("failed to generate P-256 keypair".into()))?;
        Self::from_pkcs8(doc.as_ref())
    }

    pub fn from_pkcs8(pkcs8: &[u8]) -> Result<Self, T3Error> {
        let rng = SystemRandom::new();
        let keypair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8, &rng)
            .map_err(|_| T3Error::Crypto("invalid P-256 pkcs8 keypair".into()))?;
        let pub_bytes = keypair.public_key().as_ref();
        if pub_bytes.len() != 65 || pub_bytes[0] != 0x04 {
            return Err(T3Error::Crypto("unexpected P-256 public key format".into()));
        }
        let public_jwk = DpopPublicJwk {
            crv: "P-256".to_string(),
            kty: "EC".to_string(),
            x: URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]),
            y: URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]),
        };
        let thumbprint = public_jwk.thumbprint();
        Ok(Self {
            pkcs8: pkcs8.to_vec(),
            keypair,
            public_jwk,
            thumbprint,
        })
    }

    pub fn pkcs8_bytes(&self) -> &[u8] {
        &self.pkcs8
    }

    pub fn public_jwk(&self) -> &DpopPublicJwk {
        &self.public_jwk
    }

    pub fn thumbprint(&self) -> &str {
        &self.thumbprint
    }

    pub fn sign_proof(
        &self,
        method: &str,
        url: &str,
        access_token: Option<&str>,
    ) -> Result<String, T3Error> {
        let iat = now_unix_secs();
        let jti = random_jti()?;
        self.sign_proof_with(method, url, access_token, iat, &jti)
    }

    pub fn sign_proof_with(
        &self,
        method: &str,
        url: &str,
        access_token: Option<&str>,
        iat: i64,
        jti: &str,
    ) -> Result<String, T3Error> {
        let htm = method.trim().to_ascii_uppercase();
        if htm.is_empty() {
            return Err(T3Error::Crypto("dpop htm cannot be empty".into()));
        }
        if jti.trim().is_empty() {
            return Err(T3Error::Crypto("dpop jti cannot be empty".into()));
        }
        let htu = normalize_htu(url)?;
        let ath = access_token.map(access_token_hash);
        let header = DpopHeader {
            alg: DPOP_ALG.to_string(),
            jwk: self.public_jwk.clone(),
            typ: DPOP_TYP.to_string(),
        };
        let claims = DpopClaims {
            ath,
            htm,
            htu,
            iat,
            jti: jti.to_string(),
        };
        let header_json = serde_json::to_vec(&header)
            .map_err(|e| T3Error::Serialization(format!("dpop header: {e}")))?;
        let claims_json = serde_json::to_vec(&claims)
            .map_err(|e| T3Error::Serialization(format!("dpop claims: {e}")))?;
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header_json),
            URL_SAFE_NO_PAD.encode(claims_json)
        );
        let rng = SystemRandom::new();
        let sig = self
            .keypair
            .sign(&rng, signing_input.as_bytes())
            .map_err(|_| T3Error::Crypto("failed to sign dpop proof".into()))?;
        Ok(format!(
            "{}.{}",
            signing_input,
            URL_SAFE_NO_PAD.encode(sig.as_ref())
        ))
    }
}

pub fn access_token_hash(token: &str) -> String {
    let hash = digest(&SHA256, token.as_bytes());
    URL_SAFE_NO_PAD.encode(hash.as_ref())
}

pub fn normalize_htu(raw_url: &str) -> Result<String, T3Error> {
    let mut parsed =
        Url::parse(raw_url).map_err(|e| T3Error::InvalidUrl(format!("{raw_url}: {e}")))?;
    match parsed.scheme() {
        "http" | "https" => {}
        "ws" => {
            parsed
                .set_scheme("http")
                .map_err(|_| T3Error::InvalidUrl(raw_url.to_string()))?;
        }
        "wss" => {
            parsed
                .set_scheme("https")
                .map_err(|_| T3Error::InvalidUrl(raw_url.to_string()))?;
        }
        other => {
            return Err(T3Error::InvalidUrl(format!(
                "unsupported dpop htu scheme: {other}"
            )));
        }
    }
    parsed.set_query(None);
    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

pub fn verify_dpop_proof(
    proof: &str,
    expected_method: &str,
    expected_url: &str,
    expected_access_token: Option<&str>,
    expected_thumbprint: Option<&str>,
    now_secs: i64,
    max_skew_secs: i64,
) -> Result<VerifiedDpopProof, T3Error> {
    let mut parts = proof.split('.');
    let Some(header_b64) = parts.next() else {
        return Err(T3Error::Crypto("malformed dpop jwt".into()));
    };
    let Some(claims_b64) = parts.next() else {
        return Err(T3Error::Crypto("malformed dpop jwt".into()));
    };
    let Some(sig_b64) = parts.next() else {
        return Err(T3Error::Crypto("malformed dpop jwt".into()));
    };
    if parts.next().is_some() {
        return Err(T3Error::Crypto("malformed dpop jwt: extra segment".into()));
    }

    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64)
        .map_err(|e| T3Error::Crypto(format!("invalid dpop header encoding: {e}")))?;
    let claims_bytes = URL_SAFE_NO_PAD
        .decode(claims_b64)
        .map_err(|e| T3Error::Crypto(format!("invalid dpop claims encoding: {e}")))?;
    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|e| T3Error::Crypto(format!("invalid dpop signature encoding: {e}")))?;

    let header: DpopHeader = serde_json::from_slice(&header_bytes)
        .map_err(|e| T3Error::Crypto(format!("invalid dpop header json: {e}")))?;
    if header.typ != DPOP_TYP {
        return Err(T3Error::Crypto(format!(
            "unexpected dpop typ: {}",
            header.typ
        )));
    }
    if header.alg != DPOP_ALG {
        return Err(T3Error::Crypto(format!(
            "unexpected dpop alg: {}",
            header.alg
        )));
    }

    let sec1 = header.jwk.sec1_uncompressed()?;
    let signing_input = format!("{header_b64}.{claims_b64}");
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &sec1)
        .verify(signing_input.as_bytes(), &sig_bytes)
        .map_err(|_| T3Error::Crypto("dpop signature verification failed".into()))?;

    let claims: DpopClaims = serde_json::from_slice(&claims_bytes)
        .map_err(|e| T3Error::Crypto(format!("invalid dpop claims json: {e}")))?;
    let thumbprint = header.jwk.thumbprint();
    if let Some(expected_jkt) = expected_thumbprint {
        if thumbprint != expected_jkt {
            return Err(T3Error::Crypto("dpop jwk thumbprint mismatch".into()));
        }
    }
    if claims.jti.trim().is_empty() {
        return Err(T3Error::Crypto("dpop jti cannot be empty".into()));
    }
    if claims.htm != expected_method.trim().to_ascii_uppercase() {
        return Err(T3Error::Crypto(format!(
            "dpop htm mismatch: got {}, expected {}",
            claims.htm, expected_method
        )));
    }
    let expected_htu = normalize_htu(expected_url)?;
    if claims.htu != expected_htu {
        return Err(T3Error::Crypto(format!(
            "dpop htu mismatch: got {}, expected {}",
            claims.htu, expected_htu
        )));
    }
    if (now_secs - claims.iat).abs() > max_skew_secs {
        return Err(T3Error::Crypto("dpop iat outside allowed clock skew".into()));
    }
    if let Some(token) = expected_access_token {
        let expected_ath = access_token_hash(token);
        if claims.ath.as_deref() != Some(expected_ath.as_str()) {
            return Err(T3Error::Crypto("dpop ath mismatch".into()));
        }
    }

    Ok(VerifiedDpopProof {
        thumbprint,
        jwk: header.jwk,
        htm: claims.htm,
        htu: claims.htu,
        iat: claims.iat,
        jti: claims.jti,
        ath: claims.ath,
    })
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_jti() -> Result<String, T3Error> {
    let rng = SystemRandom::new();
    let mut buf = [0u8; 16];
    rng.fill(&mut buf)
        .map_err(|_| T3Error::Crypto("failed to generate dpop jti".into()))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keypair_roundtrips_pkcs8_and_redacts_debug() {
        let kp = DpopKeyPair::generate().unwrap();
        let restored = DpopKeyPair::from_pkcs8(kp.pkcs8_bytes()).unwrap();
        assert_eq!(kp.public_jwk(), restored.public_jwk());
        assert_eq!(kp.thumbprint(), restored.thumbprint());
        assert_eq!(kp.public_jwk().kty, "EC");
        assert_eq!(kp.public_jwk().crv, "P-256");
        assert_eq!(URL_SAFE_NO_PAD.decode(&kp.public_jwk().x).unwrap().len(), 32);
        assert_eq!(URL_SAFE_NO_PAD.decode(&kp.public_jwk().y).unwrap().len(), 32);
        assert_eq!(URL_SAFE_NO_PAD.decode(kp.thumbprint()).unwrap().len(), 32);

        let dbg = format!("{kp:?}");
        assert!(dbg.contains("[redacted]"));
        assert!(dbg.contains(kp.thumbprint()));
    }

    #[test]
    fn normalize_htu_strips_query_fragment_default_ports_and_converts_ws() {
        assert_eq!(
            normalize_htu("https://Box.Tailnet.ts.net:443/oauth/token?foo=1#bar").unwrap(),
            "https://box.tailnet.ts.net/oauth/token"
        );
        assert_eq!(
            normalize_htu("wss://box.tailnet.ts.net:443/ws?wsTicket=abc&dpop=xyz").unwrap(),
            "https://box.tailnet.ts.net/ws"
        );
        assert_eq!(
            normalize_htu("ws://127.0.0.1:8080/ws?wsTicket=abc").unwrap(),
            "http://127.0.0.1:8080/ws"
        );
        assert_eq!(
            normalize_htu("http://example.com:80/api/auth/websocket-ticket/rpc?x=1").unwrap(),
            "http://example.com/api/auth/websocket-ticket/rpc"
        );
        assert!(normalize_htu("ftp://example.com/path").is_err());
    }

    #[test]
    fn sign_and_verify_dpop_proof_with_and_without_ath() {
        let kp = DpopKeyPair::generate().unwrap();
        let now = 1_750_000_000;

        let bootstrap_proof = kp
            .sign_proof_with("post", "https://box.tailnet.ts.net/oauth/token?ignore=1", None, now, "jti-1")
            .unwrap();
        let verified = verify_dpop_proof(
            &bootstrap_proof,
            "POST",
            "https://box.tailnet.ts.net/oauth/token",
            None,
            Some(kp.thumbprint()),
            now + 10,
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .unwrap();
        assert_eq!(verified.htm, "POST");
        assert_eq!(verified.htu, "https://box.tailnet.ts.net/oauth/token");
        assert_eq!(verified.jti, "jti-1");
        assert_eq!(verified.ath, None);
        assert_eq!(verified.thumbprint, kp.thumbprint());

        let token = "secret-dpop-access-token";
        let ticket_proof = kp
            .sign_proof_with(
                "POST",
                "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
                Some(token),
                now,
                "jti-2",
            )
            .unwrap();
        let verified_ath = verify_dpop_proof(
            &ticket_proof,
            "POST",
            "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
            Some(token),
            Some(kp.thumbprint()),
            now,
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .unwrap();
        assert_eq!(verified_ath.ath.as_deref(), Some(access_token_hash(token).as_str()));

        assert!(verify_dpop_proof(
            &ticket_proof,
            "GET",
            "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
            Some(token),
            Some(kp.thumbprint()),
            now,
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .is_err());

        assert!(verify_dpop_proof(
            &ticket_proof,
            "POST",
            "https://box.tailnet.ts.net/api/auth/websocket-ticket",
            Some(token),
            Some(kp.thumbprint()),
            now,
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .is_err());

        assert!(verify_dpop_proof(
            &ticket_proof,
            "POST",
            "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
            Some("wrong-token"),
            Some(kp.thumbprint()),
            now,
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .is_err());

        assert!(verify_dpop_proof(
            &ticket_proof,
            "POST",
            "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
            Some(token),
            Some("wrong-thumbprint"),
            now,
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .is_err());

        assert!(verify_dpop_proof(
            &ticket_proof,
            "POST",
            "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
            Some(token),
            Some(kp.thumbprint()),
            now + DPOP_MAX_CLOCK_SKEW_SECS + 1,
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .is_err());

        let mut tampered = ticket_proof.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'A' { 'B' } else { 'A' });
        assert!(verify_dpop_proof(
            &tampered,
            "POST",
            "https://box.tailnet.ts.net/api/auth/websocket-ticket/rpc",
            Some(token),
            Some(kp.thumbprint()),
            now,
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .is_err());
    }
}
