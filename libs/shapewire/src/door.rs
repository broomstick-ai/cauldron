//! **THE DOOR KEY, PROVED AND NEVER SENT — challenge-response v2.**
//!
//! Before v2 a client answered `welcome {auth_required:true}` with
//! `{"type":"auth","secret":"<key>"}`: the key crossed the wire to WHOEVER was
//! listening on the port. A process that took the port after the daemon
//! stopped, and spoke the welcome, collected the key verbatim. v2 keeps the
//! same three frames and changes what they carry:
//!
//! ```text
//! server → {"type":"welcome", …, "auth_required":true,
//!           "challenge":{"v":2,"alg":"hmac-sha256","server_nonce":"<64 hex>"}}
//! client → {"type":"auth","proof":{"v":2,"client_nonce":"<64 hex>",
//!           "mac":"<hex HMAC-SHA256(key, \"cauldron-door-v2 client|\" + server_nonce + \"|\" + client_nonce)>"}}
//! server → {"type":"auth_ack","ok":true,"bearer":"…",
//!           "server_mac":"<hex HMAC-SHA256(key, \"cauldron-door-v2 server|\" + server_nonce + \"|\" + client_nonce)>"}
//! ```
//!
//! * **The key never crosses the wire.** A listener that does not hold it sees
//!   one MAC over a nonce it chose and a nonce the client chose; a door key is
//!   256 random bits, so that MAC is not a guessable function of anything.
//! * **The proof cannot be replayed.** It is bound to the server nonce of ONE
//!   connection; the daemon picks a fresh one per connection.
//! * **The daemon proves itself too.** `server_mac` is bound to the CLIENT's
//!   fresh nonce, so only a holder of the key can produce it. A client checks it
//!   BEFORE it sends any request or trusts any response ([`Answer::check_ack`]).
//! * **The two MACs are domain-separated** by their labels, so a client's MAC
//!   can never be reflected back as a server's.
//!
//! The key is the configured secret's UTF-8 bytes, exactly as given: a minted
//! door key is its 64 hex characters (not the 32 bytes they spell), and a
//! configured `secret` is whatever string was configured. A short configured
//! secret is guessable OFFLINE from one captured MAC; a minted key is not.
//!
//! This module is in the floor behind the `door` feature (sha2 + uuid), so a
//! face links the client half without the producer runtime. The producer half
//! is [`crate::server::Door`].

use serde::{Deserialize, Serialize};
#[cfg(feature = "door")]
use serde_json::{json, Value};
#[cfg(feature = "door")]
use sha2::{Digest, Sha256};

#[cfg(feature = "door")]
use crate::token::{hex_decode, hex_encode};

/// The protocol version this module speaks.
pub const VERSION: u32 = 2;
/// The one MAC this version uses.
pub const ALG: &str = "hmac-sha256";
/// **THE AUTH METHOD NAMES** (the welcome's `auth_methods`, the `auth`
/// frame's `method`). `key` sends the secret itself (the form every door
/// took before v2); `proof-v2` is this module's challenge-response.
pub const METHOD_KEY: &str = "key";
/// See [`METHOD_KEY`].
pub const METHOD_PROOF: &str = "proof-v2";
/// Bytes in a nonce (hex on the wire: twice as many characters).
pub const NONCE_BYTES: usize = 32;

#[cfg(feature = "door")]
const CLIENT_LABEL: &str = "cauldron-door-v2 client|";
#[cfg(feature = "door")]
const SERVER_LABEL: &str = "cauldron-door-v2 server|";

/// **THE WELCOME'S CHALLENGE** — `{"v":2,"alg":"hmac-sha256","server_nonce":…}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    pub v: u32,
    pub alg: String,
    pub server_nonce: String,
}

impl Challenge {
    /// A fresh challenge, one per connection.
    #[cfg(feature = "door")]
    pub fn fresh() -> Self {
        Self {
            v: VERSION,
            alg: ALG.to_string(),
            server_nonce: nonce(),
        }
    }

    /// Is this a v2 challenge this module can answer? A different version or
    /// algorithm, or a nonce that is not 64 hex characters, is not.
    pub fn is_v2(&self) -> bool {
        self.v == VERSION && self.alg == ALG && is_nonce(&self.server_nonce)
    }
}

/// **THE CLIENT'S PROOF** — `{"v":2,"client_nonce":…,"mac":…}`, on `auth`.
///
/// Not a credential anyone can reuse (it is bound to one connection's server
/// nonce), but `Debug` still elides the MAC: it is a function of the key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    pub v: u32,
    pub client_nonce: String,
    pub mac: String,
}

impl std::fmt::Debug for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proof")
            .field("v", &self.v)
            .field("client_nonce", &self.client_nonce)
            .field("mac", &"<elided>")
            .finish()
    }
}

/// `ws://127.0.0.1:3653/ws` → `127.0.0.1:3653`: the address a refusal names.
pub fn listener_of(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    rest.split('/').next().unwrap_or(rest)
}

fn is_nonce(s: &str) -> bool {
    s.len() == NONCE_BYTES * 2 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// **WHY A CLIENT REFUSED THE LISTENER, OR THE LISTENER REFUSED IT.**
///
/// Every variant is decided before any request is sent. [`Self::explain`]
/// writes the sentence, naming the address the caller dialled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoorError {
    /// The welcome says no key is needed and offers no v2 challenge, and this
    /// client holds one. A keyless
    /// daemon is older than the door key (0.1.17 is one) — or a listener pretending to be one so it can
    /// receive requests.
    KeylessListener,
    /// The welcome asks for the key but offers no v2 challenge: an older daemon
    /// that would take the key in plain form, or a listener posing as one.
    NoChallenge,
    /// The welcome asks for a key and this client holds none.
    NoKey,
    /// The listener accepted the proof but its `server_mac` was missing or
    /// wrong: it does not hold the key.
    ServerUnproven,
    /// The daemon refused the proof (`auth_ack {ok:false}`), with its words.
    Refused(String),
    /// A frame that was not the welcome or the `auth_ack` it should have been.
    Unexpected(String),
}

impl DoorError {
    /// The sentence a user reads. `at` is the address dialled
    /// (`127.0.0.1:3653`, `ws://…`).
    pub fn explain(&self, at: &str) -> String {
        match self {
            DoorError::KeylessListener => format!(
                "the listener on {at} says it needs no door key, but this client holds one \
                 (door.secret); refusing to use it, and nothing was sent. A keyless threads \
                 daemon is older than this client (0.1.17 is one): roll the whole bundle back \
                 together, not one part of it. Otherwise the listener is not the daemon."
            ),
            DoorError::NoChallenge => format!(
                "the listener on {at} asked for the door key in plain form and offered no v2 \
                 challenge; this client never sends the key itself, so nothing was sent. If the \
                 daemon is older than this client, update the bundle as a whole; otherwise the \
                 listener is not the daemon."
            ),
            DoorError::NoKey => format!(
                "the daemon on {at} requires its door key (door.secret) and this client has none"
            ),
            DoorError::ServerUnproven => format!(
                "the listener on {at} could not prove it holds the door key; nothing was sent"
            ),
            DoorError::Refused(why) => {
                format!("the daemon on {at} refused this client's door key proof: {why}")
            }
            DoorError::Unexpected(what) => {
                format!("the listener on {at} broke the handshake ({what}); nothing was sent")
            }
        }
    }
}

#[cfg(feature = "door")]
mod keyed {
    use super::*;

    /// 32 bytes from two v4 UUIDs, as hex. 244 of the 256 bits are random (each
    /// v4 UUID fixes six); the run token's machine key is minted the same way.
    pub fn nonce() -> String {
        let mut b = [0u8; NONCE_BYTES];
        b[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        b[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        hex_encode(&b)
    }

    /// HMAC-SHA256 (RFC 2104) with a key of any length.
    pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
        const BLOCK: usize = 64;
        let mut k = [0u8; BLOCK];
        if key.len() > BLOCK {
            k[..32].copy_from_slice(&Sha256::digest(key));
        } else {
            k[..key.len()].copy_from_slice(key);
        }
        let mut ipad = [0u8; BLOCK];
        let mut opad = [0u8; BLOCK];
        for i in 0..BLOCK {
            ipad[i] = k[i] ^ 0x36;
            opad[i] = k[i] ^ 0x5c;
        }
        let inner = Sha256::new().chain_update(ipad).chain_update(msg).finalize();
        let outer = Sha256::new().chain_update(opad).chain_update(inner).finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&outer);
        out
    }

    fn mac(label: &str, key: &str, server_nonce: &str, client_nonce: &str) -> [u8; 32] {
        let msg = format!("{label}{server_nonce}|{client_nonce}");
        hmac_sha256(key.as_bytes(), msg.as_bytes())
    }

    /// The client's MAC, hex.
    pub fn client_mac(key: &str, server_nonce: &str, client_nonce: &str) -> String {
        hex_encode(&mac(CLIENT_LABEL, key, server_nonce, client_nonce))
    }

    /// The daemon's MAC, hex.
    pub fn server_mac(key: &str, server_nonce: &str, client_nonce: &str) -> String {
        hex_encode(&mac(SERVER_LABEL, key, server_nonce, client_nonce))
    }

    /// Constant-time comparison of a presented hex MAC against the expected bytes.
    fn mac_matches(expected: &[u8; 32], presented_hex: &str) -> bool {
        let Some(given) = hex_decode(presented_hex) else {
            return false;
        };
        if given.len() != expected.len() {
            return false;
        }
        expected.iter().zip(&given).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }

    /// **THE DAEMON'S CHECK.** Does `proof` answer `challenge` under `key`?
    /// Wrong version, a malformed nonce or a wrong MAC is `false`.
    pub fn verify_proof(key: &str, challenge: &Challenge, proof: &Proof) -> bool {
        if proof.v != VERSION || !is_nonce(&proof.client_nonce) {
            return false;
        }
        let expected = mac(CLIENT_LABEL, key, &challenge.server_nonce, &proof.client_nonce);
        mac_matches(&expected, &proof.mac)
    }

    /// **A CLIENT'S HALF OF ONE HANDSHAKE**: the proof it sends, and the server MAC
    /// it will accept.
    pub struct Answer {
        proof: Proof,
        expect: [u8; 32],
    }

    impl std::fmt::Debug for Answer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Answer").field("proof", &self.proof).finish_non_exhaustive()
        }
    }

    impl Answer {
        /// Answer a v2 challenge with `key`. `None` when the challenge is not v2.
        pub fn new(key: &str, challenge: &Challenge) -> Option<Self> {
            if !challenge.is_v2() {
                return None;
            }
            let client_nonce = nonce();
            let mac_hex = client_mac(key, &challenge.server_nonce, &client_nonce);
            let expect = mac(SERVER_LABEL, key, &challenge.server_nonce, &client_nonce);
            Some(Self {
                proof: Proof {
                    v: VERSION,
                    client_nonce,
                    mac: mac_hex,
                },
                expect,
            })
        }

        pub fn proof(&self) -> &Proof {
            &self.proof
        }

        /// The `auth` frame, with any extra fields (`consumer`, `principal`)
        /// merged in. Never carries a `secret`.
        pub fn auth_frame(&self, extra: Value) -> Value {
            let mut frame = json!({"type": "auth", "method": METHOD_PROOF, "proof": self.proof});
            if let (Some(obj), Value::Object(more)) = (frame.as_object_mut(), extra) {
                for (k, v) in more {
                    if k != "type" && k != "secret" && k != "proof" && k != "method" {
                        obj.insert(k, v);
                    }
                }
            }
            frame
        }

        /// Is `server_mac` the daemon's proof for THIS handshake?
        pub fn check_server_mac(&self, server_mac: Option<&str>) -> Result<(), DoorError> {
            match server_mac {
                Some(m) if mac_matches(&self.expect, m) => Ok(()),
                _ => Err(DoorError::ServerUnproven),
            }
        }

        /// **CHECK THE `auth_ack`, BEFORE ANY REQUEST.** `ok:false` is
        /// [`DoorError::Refused`] with the daemon's message; `ok:true` must carry
        /// this handshake's `server_mac`.
        pub fn check_ack(&self, ack: &Value) -> Result<(), DoorError> {
            if ack.get("type").and_then(Value::as_str) != Some("auth_ack") {
                return Err(DoorError::Unexpected(format!(
                    "expected auth_ack, got {}",
                    ack.get("type").and_then(Value::as_str).unwrap_or("a frame with no type")
                )));
            }
            if ack.get("ok").and_then(Value::as_bool) != Some(true) {
                let why = ack
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("credentials not accepted")
                    .to_string();
                return Err(DoorError::Refused(why));
            }
            self.check_server_mac(ack.get("server_mac").and_then(Value::as_str))
        }
    }

    /// The v2 challenge a welcome offers, if it lists `proof-v2` (or lists no
    /// methods) and carries one this build can read.
    fn offered(welcome: &Value) -> Option<Challenge> {
        if let Some(methods) = welcome.get("auth_methods").and_then(Value::as_array) {
            if !methods.iter().any(|m| m.as_str() == Some(METHOD_PROOF)) {
                return None;
            }
        }
        welcome.get("challenge").cloned().and_then(|c| serde_json::from_value::<Challenge>(c).ok())
    }

    /// **WHAT A CLIENT DOES WITH A WELCOME.** `key` is the door key (or configured
    /// secret) the client holds, if any.
    ///
    /// * `Ok(None)`: the socket is open and this client holds no key; send no
    ///   `auth`.
    /// * `Ok(Some(answer))`: send `answer.auth_frame(..)`, then check the ack with
    ///   [`Answer::check_ack`] before anything else.
    /// * `Err`: close; nothing was sent. A held key with an open welcome that
    ///   offers NO v2 challenge is refused ([`DoorError::KeylessListener`]): a
    ///   listener can claim to be keyless to receive the client's requests. An
    ///   open welcome that offers one is answered like a closed one, and the
    ///   listener must prove the key back before anything else is sent.
    pub fn respond(welcome: &Value, key: Option<&str>) -> Result<Option<Answer>, DoorError> {
        if welcome.get("type").and_then(Value::as_str) != Some("welcome") {
            return Err(DoorError::Unexpected(format!(
                "expected welcome, got {}",
                welcome.get("type").and_then(Value::as_str).unwrap_or("a frame with no type")
            )));
        }
        let required = welcome.get("auth_required").and_then(Value::as_bool).unwrap_or(false);
        let key = key.filter(|k| !k.is_empty());
        match (required, key) {
            (false, None) => Ok(None),
            // **AN OPEN DOOR THAT STILL OFFERS THE CHALLENGE**: a daemon in a
            // transition stage serves keyless clients AND offers the v2
            // challenge. Prove the key against it; the ack's `server_mac` is
            // checked before any request, exactly as when the door is closed,
            // so a listener that is not the daemon still gets nothing it can
            // use. An open welcome with NO challenge is still refused: that is
            // an older daemon, or not the daemon.
            (false, Some(k)) => match offered(welcome) {
                Some(challenge) => Answer::new(k, &challenge).map(Some).ok_or(DoorError::KeylessListener),
                None => Err(DoorError::KeylessListener),
            },
            (true, None) => Err(DoorError::NoKey),
            (true, Some(k)) => {
                // Versioned: a door that lists its methods and not this one
                // gets nothing.
                if let Some(methods) = welcome.get("auth_methods").and_then(Value::as_array) {
                    if !methods.iter().any(|m| m.as_str() == Some(METHOD_PROOF)) {
                        return Err(DoorError::NoChallenge);
                    }
                }
                let challenge = welcome
                    .get("challenge")
                    .cloned()
                    .and_then(|c| serde_json::from_value::<Challenge>(c).ok())
                    .ok_or(DoorError::NoChallenge)?;
                Answer::new(k, &challenge).map(Some).ok_or(DoorError::NoChallenge)
            }
        }
    }

}
#[cfg(feature = "door")]
pub use keyed::*;

#[cfg(all(test, feature = "door"))]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn welcome(ch: &Challenge) -> Value {
        json!({"type":"welcome","proto":1,"daemon":"threads","daemon_version":"x","boot_id":"b",
               "auth_required":true,"challenge":ch})
    }

    #[test]
    fn an_open_welcome_that_offers_the_challenge_is_proved_and_one_without_is_refused() {
        let ch = Challenge::fresh();
        let mut open = welcome(&ch);
        open["auth_required"] = json!(false);
        open["auth_methods"] = json!(["proof-v2", "key"]);
        let a = respond(&open, Some(KEY)).unwrap().expect("an offered challenge is answered");
        let f = a.auth_frame(json!({}));
        assert!(verify_proof(KEY, &ch, &serde_json::from_value(f["proof"].clone()).unwrap()));
        assert!(f.get("secret").is_none(), "the key itself is never sent");
        // Keyless still connects; an open door with no challenge is still refused.
        assert!(matches!(respond(&open, None), Ok(None)));
        let bare = json!({"type":"welcome","auth_required":false,"auth_methods":["key"]});
        assert!(matches!(respond(&bare, Some(KEY)), Err(DoorError::KeylessListener)));
        let no_ch = json!({"type":"welcome","auth_required":false});
        assert!(matches!(respond(&no_ch, Some(KEY)), Err(DoorError::KeylessListener)));
    }

    #[test]
    fn hmac_matches_rfc_4231_vectors() {
        // Test case 2 (short key) and test case 6 (key longer than the block).
        assert_eq!(
            hex_encode(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex_encode(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    /// **THE WIRE FORMAT, PINNED.** Fixed nonces under a fixed key give these
    /// two MACs; the Python board's `_door_mac` computes the same bytes, so a
    /// change to the labels or the message layout fails here first.
    #[test]
    fn the_two_macs_are_pinned() {
        let (s, c) = ("11".repeat(32), "22".repeat(32));
        assert_eq!(
            client_mac(KEY, &s, &c),
            "d126ba9122ba9a07a824c103bd4846488a6fd2c1896685ef48269a7aa11fcc59"
        );
        assert_eq!(
            server_mac(KEY, &s, &c),
            "22787f1ebfbe5be3bae7d732c3bdf5c5a1db33960d49c670e4f0a9e43c9e394b"
        );
    }

    #[test]
    fn a_proof_verifies_and_the_server_mac_satisfies_the_client() {
        let ch = Challenge::fresh();
        assert!(ch.is_v2());
        let answer = respond(&welcome(&ch), Some(KEY)).unwrap().unwrap();
        let frame = answer.auth_frame(json!({"consumer": {"name": "x"}, "secret": "leak"}));
        assert!(frame.get("secret").is_none(), "an answer never carries the key");
        assert!(!frame.to_string().contains(KEY));
        assert_eq!(frame["consumer"]["name"], "x");
        let proof: Proof = serde_json::from_value(frame["proof"].clone()).unwrap();
        assert!(verify_proof(KEY, &ch, &proof));
        let smac = server_mac(KEY, &ch.server_nonce, &proof.client_nonce);
        answer
            .check_ack(&json!({"type":"auth_ack","ok":true,"bearer":"b","server_mac":smac}))
            .unwrap();
    }

    #[test]
    fn a_wrong_key_is_refused() {
        let ch = Challenge::fresh();
        let answer = Answer::new("not-the-key", &ch).unwrap();
        assert!(!verify_proof(KEY, &ch, answer.proof()));
    }

    #[test]
    fn a_proof_replayed_against_another_server_nonce_is_refused() {
        let first = Challenge::fresh();
        let answer = Answer::new(KEY, &first).unwrap();
        assert!(verify_proof(KEY, &first, answer.proof()));
        let second = Challenge::fresh();
        assert_ne!(first.server_nonce, second.server_nonce);
        assert!(!verify_proof(KEY, &second, answer.proof()));
    }

    #[test]
    fn a_wrong_or_missing_server_mac_is_refused_by_the_client() {
        let ch = Challenge::fresh();
        let answer = Answer::new(KEY, &ch).unwrap();
        let cn = answer.proof().client_nonce.clone();
        // Missing.
        assert_eq!(
            answer.check_ack(&json!({"type":"auth_ack","ok":true,"bearer":"b"})),
            Err(DoorError::ServerUnproven)
        );
        // Under another key.
        let other = server_mac("another key", &ch.server_nonce, &cn);
        assert_eq!(
            answer.check_ack(&json!({"type":"auth_ack","ok":true,"server_mac":other})),
            Err(DoorError::ServerUnproven)
        );
        // The CLIENT's own MAC reflected back (domain separation).
        assert_eq!(
            answer.check_ack(&json!({"type":"auth_ack","ok":true,"server_mac":answer.proof().mac})),
            Err(DoorError::ServerUnproven)
        );
        // For another client nonce (a replayed server MAC).
        let stale = server_mac(KEY, &ch.server_nonce, &nonce());
        assert_eq!(
            answer.check_ack(&json!({"type":"auth_ack","ok":true,"server_mac":stale})),
            Err(DoorError::ServerUnproven)
        );
        assert!(DoorError::ServerUnproven
            .explain("127.0.0.1:9")
            .contains("the listener on 127.0.0.1:9 could not prove it holds the door key; nothing was sent"));
    }

    #[test]
    fn a_refused_ack_carries_the_daemons_words() {
        let ch = Challenge::fresh();
        let answer = Answer::new(KEY, &ch).unwrap();
        assert_eq!(
            answer.check_ack(&json!({"type":"auth_ack","ok":false,"error":{"code":"unauthorized","message":"no"}})),
            Err(DoorError::Refused("no".into()))
        );
    }

    #[test]
    fn a_held_key_is_never_offered_to_a_listener_without_a_v2_challenge() {
        let plain = json!({"type":"welcome","auth_required":true});
        assert_eq!(respond(&plain, Some(KEY)).unwrap_err(), DoorError::NoChallenge);
        let v3 = json!({"type":"welcome","auth_required":true,
                        "challenge":{"v":3,"alg":"hmac-sha256","server_nonce":nonce()}});
        assert_eq!(respond(&v3, Some(KEY)).unwrap_err(), DoorError::NoChallenge);
        let short = json!({"type":"welcome","auth_required":true,
                           "challenge":{"v":2,"alg":"hmac-sha256","server_nonce":"ab"}});
        assert_eq!(respond(&short, Some(KEY)).unwrap_err(), DoorError::NoChallenge);
        let open = json!({"type":"welcome","auth_required":false,"bearer":"b"});
        assert_eq!(respond(&open, Some(KEY)).unwrap_err(), DoorError::KeylessListener);
        assert!(respond(&open, None).unwrap().is_none());
        assert_eq!(respond(&plain, None).unwrap_err(), DoorError::NoKey);
    }

    #[test]
    fn a_malformed_proof_is_refused() {
        let ch = Challenge::fresh();
        let good = Answer::new(KEY, &ch).unwrap().proof().clone();
        for bad in [
            Proof { v: 1, ..good.clone() },
            Proof { client_nonce: "zz".into(), ..good.clone() },
            Proof { mac: "not hex".into(), ..good.clone() },
            Proof { mac: good.mac[..10].into(), ..good.clone() },
        ] {
            assert!(!verify_proof(KEY, &ch, &bad), "{bad:?}");
        }
    }
}
