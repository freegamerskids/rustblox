//! Authentication tickets and the place join credential.
//!
//! This module implements the opt-in live provider of
//! `docs/spec/auth-ticket.md`. A caller supplies an existing web session
//! credential; the provider exchanges it for an opaque place ticket through
//! the Game Join API, with the CSRF challenge/retry dance and a bounded retry
//! policy. The join pipeline sees only [`PlaceTicket`] bytes and the
//! non-secret join metadata.
//!
//! The module is sync and socket-free at its test boundary: [`TicketHttp`] is
//! the injectable exchange and [`TicketClock`] is the injectable clock. The
//! production implementation is [`UreqTicketHttp`] with a 30 second exchange
//! timeout, no cookie jar and no automatic redirects. Every test in this
//! repository uses [`FakeTicketHttp`] and [`FakeClock`]; no default test opens
//! a socket.
//!
//! # Privacy
//!
//! [`SessionCredential`], [`AccountTicket`], [`PlaceTicket`] and the CSRF
//! cache zeroize their buffers on drop and print only a redacted marker from
//! `Debug`. Request and response types never print headers, bodies or query
//! strings. Errors contain status codes, numeric service codes and
//! classifications only.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rbx_net::roblox::ClientBuild;
use rbx_net::roblox::UdpTransport;
use rbx_net::roblox::{
    ClientConfig, ClientEvent, ClientInfo, ClientJoinInfo, ClientSession, JoinLimits,
    JoinRejection, JoinTicketError, PlaceNonce, RbxTransportJoin, RbxTransportJoinError,
    decrypt_server_fields,
};
use rbx_raknet::{Address, DisconnectReason};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing, zeroize_bytes};

/// The environment variable that carries a session credential.
pub const CREDENTIAL_ENV: &str = "RUSTBLOX_ROBLOX_COOKIE";

/// The client build word reported in the `0x90` document.
///
/// This is the pinned client version; `RccVersion` in the join script is the
/// server build and is reported separately.
pub const CLIENT_VERSION: &str = "0.750.0.7502041";

/// Reads one `RUSTBLOX_MATRIX_<name>` override for the live candidate matrix.
fn matrix_var(name: &str) -> Option<String> {
    std::env::var(format!("RUSTBLOX_MATRIX_{name}")).ok()
}

/// The client identity the join advertises: platform, product and the build
/// whose security key and ticket-hash mixer sign the `0x8A`.
///
/// The default is the Android build: its key and mixer are read from that
/// client's own successful join, so the three `0x8A` fields agree the way an
/// official client's do (`docs/spec/rtcio-app.md` §8.14). The same platform
/// and product go into the `0x90` document; a mismatch between the two
/// messages is a fingerprint no official client produces. `PLATFORM` selects
/// the desktop or rustblox spellings for a probe.
fn join_identity() -> (&'static str, String, ClientBuild) {
    let product = || match matrix_var("PRODUCT") {
        Some(value) if value == "client" => "Client".to_owned(),
        Some(value) if !value.is_empty() => value,
        // Both official images write a one-byte `?` product.
        _ => "?".to_owned(),
    };
    match matrix_var("PLATFORM").as_deref() {
        Some("osx") => ("OSX", product(), ClientBuild::Desktop),
        Some("windows") => ("Windows", product(), ClientBuild::Desktop),
        Some("rustblox") => ("rustblox", "rustblox".to_owned(), ClientBuild::Desktop),
        _ => ("Android", product(), ClientBuild::Android),
    }
}

/// The `ClientVersion` word for the `0x90` document.
fn matrix_client_version(rcc: Option<&str>) -> String {
    match matrix_var("CLIENT_VERSION").as_deref() {
        Some("rcc") => rcc.unwrap_or(CLIENT_VERSION).to_owned(),
        Some(value) if !value.is_empty() => value.to_owned(),
        _ => CLIENT_VERSION.to_owned(),
    }
}

/// The largest accepted place ticket, in bytes.
pub const PLACE_TICKET_MAX_BYTES: usize = 16 * 1024;

/// The largest accepted account authentication ticket, in bytes.
pub const ACCOUNT_TICKET_MAX_BYTES: usize = 16 * 1024;

/// The largest accepted CSRF token, in bytes.
pub const CSRF_TOKEN_MAX_BYTES: usize = 4 * 1024;

/// The largest accepted client assertion, in bytes.
pub const CLIENT_ASSERTION_MAX_BYTES: usize = 64 * 1024;

/// The largest accepted JSON response body, in bytes.
pub const JSON_BODY_MAX_BYTES: usize = 1024 * 1024;

/// The largest accepted legacy join script, in bytes.
pub const JOIN_SCRIPT_MAX_BYTES: usize = 4 * 1024 * 1024;

/// The largest accepted session credential file, in bytes.
pub const CREDENTIAL_MAX_BYTES: usize = 64 * 1024;

/// The local freshness margin of a place ticket, in milliseconds.
pub const TICKET_FRESHNESS_MS: u64 = 120_000;

/// The HTTP user agent sent by the live provider.
pub const DEFAULT_USER_AGENT: &str = concat!(
    "rustblox/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/freegamerskids/rustblox)"
);

/// The user agent the Game Join API requires.
///
/// The live endpoint answers a non-client agent with HTTP 200 and
/// `status: 12` ("Unable to join Game 211"), i.e. a well-formed refusal that
/// never names the real cause. The official client sends
/// `Roblox/WinInet` on this route; the ticket, auth and join-script routes
/// accept rustblox's own agent. See `docs/spec/auth-ticket.md` 4.4.3.
pub const GAME_JOIN_USER_AGENT: &str = "Roblox/WinInet";

/// Connect timeout of the production HTTP transport.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Whole-exchange timeout of the production HTTP transport.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The fixed `Origin` value used by the browser-shaped routes.
const ORIGIN: &str = "https://www.roblox.com";

/// The fixed `Referer` value used by the browser-shaped routes.
const REFERER: &str = "https://www.roblox.com/";

/// The maximum number of redirects followed for one request.
const MAX_REDIRECTS: u8 = 3;

/// The maximum retry delay accepted from `Retry-After`.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// The default number of attempts for one logical request.
const DEFAULT_ATTEMPTS: u8 = 3;

/// The hosts a credential may be sent to.
const ALLOWED_HOSTS: [&str; 4] = [
    "auth.roblox.com",
    "gamejoin.roblox.com",
    "www.roblox.com",
    "assetgame.roblox.com",
];

/// The `X-CSRF-TOKEN` request header.
const CSRF_REQUEST_HEADER: &str = "X-CSRF-TOKEN";

/// The `x-csrf-token` response header.
const CSRF_RESPONSE_HEADER: &str = "x-csrf-token";

// ---------------------------------------------------------------------------
// Secret values
// ---------------------------------------------------------------------------

/// A caller-supplied web session credential (the `.ROBLOSECURITY` value).
///
/// There is no `Clone`, `Display`, serialization or public byte accessor.
/// The bytes are validated as printable ASCII without control characters or
/// a cookie separator, are zeroized on drop, and are exposed only to this
/// module's provider implementation.
pub struct SessionCredential {
    bytes: Vec<u8>,
}

impl SessionCredential {
    /// Wraps a non-empty cookie value.
    ///
    /// Rejects empty input, NUL, CR, LF, semicolon, whitespace and non-ASCII
    /// bytes. Those characters cannot appear in the single cookie value this
    /// provider sends and would be a header-injection or cookie-smuggling
    /// risk.
    pub fn new(mut bytes: Vec<u8>) -> Result<Self, TicketError> {
        let valid = !bytes.is_empty()
            && bytes.len() <= CREDENTIAL_MAX_BYTES
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_graphic() && !matches!(*byte, b';' | b'"' | b'\\'));
        if !valid {
            zeroize_bytes(&mut bytes);
            if bytes.is_empty() {
                return Err(TicketError::NoCredential);
            }
            return Err(TicketError::InvalidCredential);
        }
        Ok(Self { bytes })
    }

    /// The credential length in bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the credential is empty. A constructed credential never is.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The credential bytes, for the provider implementation only.
    pub(crate) fn expose(&self) -> &[u8] {
        &self.bytes
    }

    /// A non-reversible scope identifier used to keep the CSRF cache tied to
    /// one credential.
    fn digest(&self) -> [u8; 32] {
        let digest = Sha256::digest(&self.bytes);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }

    #[cfg(test)]
    fn scrub_for_test(&mut self) {
        scrub(&mut self.bytes);
    }
}

impl fmt::Debug for SessionCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionCredential(<redacted>)")
    }
}

impl Drop for SessionCredential {
    fn drop(&mut self) {
        scrub(&mut self.bytes);
    }
}

/// A one-time account authentication ticket.
///
/// It is returned by [`LiveTicketProvider::account_ticket`] and is never
/// carried in `0x8A`. The bytes are zeroized on drop.
pub struct AccountTicket {
    bytes: Vec<u8>,
}

impl AccountTicket {
    /// Wraps a launch URI's `gameinfo` value as an opaque ticket.
    ///
    /// The value is only validated for size and unsafe control bytes;
    /// constructing it never parses or decodes it. The caller owns the ticket
    /// and it is zeroized on drop.
    pub fn from_launch_bytes(mut bytes: Vec<u8>) -> Result<Self, TicketError> {
        if let Err(error) = validate_ticket_bytes(&bytes, ACCOUNT_TICKET_MAX_BYTES) {
            scrub(&mut bytes);
            return Err(error);
        }
        Ok(Self { bytes })
    }

    /// The opaque ticket bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The ticket length in bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the ticket is empty. A returned ticket never is.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    #[cfg(test)]
    fn scrub_for_test(&mut self) {
        scrub(&mut self.bytes);
    }
}

impl fmt::Debug for AccountTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AccountTicket(<redacted>)")
    }
}

impl Drop for AccountTicket {
    fn drop(&mut self) {
        scrub(&mut self.bytes);
    }
}

/// An opaque place ticket, exactly the bytes of the join response's
/// `ClientTicket`.
///
/// The value is moved into one join attempt and has no `Clone`, `Display` or
/// serialization. Its bytes and its session id are zeroized on drop.
pub struct PlaceTicket {
    bytes: Vec<u8>,
    join: PlaceJoin,
    acquired_at_ms: u64,
}

impl PlaceTicket {
    /// The opaque ticket bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The ticket length in bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the ticket is empty. A returned ticket never is.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The non-secret join metadata returned with the ticket.
    pub fn join(&self) -> &PlaceJoin {
        &self.join
    }

    /// Opens the join ticket's encrypted server fields with a local scalar.
    ///
    /// The key is caller-supplied: the official client's scalar is not part of
    /// the join response (`docs/spec/join-ticket-encryption.md` §5). The bytes
    /// are used once and never stored here.
    pub fn with_join_ticket_key(mut self, scalar: &[u8; 32]) -> Result<Self, TicketError> {
        self.join.decrypt_server_fields(scalar)?;
        Ok(self)
    }

    /// The local acquisition time in milliseconds.
    pub fn acquired_at_ms(&self) -> u64 {
        self.acquired_at_ms
    }

    /// The local expiry the join pipeline enforces: acquisition plus
    /// [`TICKET_FRESHNESS_MS`].
    pub fn expires_at_ms(&self) -> u64 {
        self.acquired_at_ms.saturating_add(TICKET_FRESHNESS_MS)
    }

    /// Whether the ticket may still be placed in `0x8A`.
    pub fn is_fresh(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.acquired_at_ms) <= TICKET_FRESHNESS_MS
    }

    /// Splits the ticket into its join metadata and a zeroizing byte buffer.
    ///
    /// The caller must move the bytes into the join request and drop the
    /// returned buffer immediately after. This exists because the join
    /// pipeline needs both pieces at once without cloning either.
    pub fn into_parts(mut self) -> (PlaceJoin, zeroize::Zeroizing<Vec<u8>>) {
        let join = std::mem::take(&mut self.join);
        let bytes = zeroize::Zeroizing::new(std::mem::take(&mut self.bytes));
        (join, bytes)
    }

    /// Builds a ticket from static test bytes with empty join metadata.
    ///
    /// This is a test helper. It is not part of the production acquisition
    /// path and its `acquired_at_ms` is zero.
    pub fn from_static(bytes: &'static [u8]) -> Self {
        Self {
            bytes: bytes.to_vec(),
            join: PlaceJoin::default(),
            acquired_at_ms: 0,
        }
    }

    /// Builds a ticket from test parts.
    ///
    /// This is a test helper; the constructor performs no network or clock
    /// access. Prefer [`PlaceTicket::from_static`] when metadata is irrelevant.
    #[doc(hidden)]
    pub fn from_test_parts(bytes: Vec<u8>, join: PlaceJoin, acquired_at_ms: u64) -> Self {
        Self {
            bytes,
            join,
            acquired_at_ms,
        }
    }

    /// The production constructor, used after a validated join response.
    fn acquired(bytes: Vec<u8>, join: PlaceJoin, acquired_at_ms: u64) -> Self {
        Self {
            bytes,
            join,
            acquired_at_ms,
        }
    }

    #[cfg(test)]
    fn scrub_for_test(&mut self) {
        scrub(&mut self.bytes);
    }
}

impl fmt::Debug for PlaceTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlaceTicket")
            .field("bytes", &"<redacted>")
            .field("len", &self.bytes.len())
            .field("join", &self.join)
            .field("acquired_at_ms", &self.acquired_at_ms)
            .finish()
    }
}

impl Drop for PlaceTicket {
    fn drop(&mut self) {
        scrub(&mut self.bytes);
    }
}

/// One place join target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlaceTarget {
    /// Place to join.
    pub place_id: i64,
    /// `gameId` for `/v1/join-game-instance`; `None` for matchmaking.
    pub job_id: Option<JobId>,
    /// Whether this is a teleport join.
    pub teleport: bool,
}

impl PlaceTarget {
    /// Builds a matchmaking target for one place.
    pub fn matchmaking(place_id: i64) -> Self {
        Self {
            place_id,
            job_id: None,
            teleport: false,
        }
    }

    /// Builds a target for a specific job id.
    pub fn job(place_id: i64, job_id: JobId) -> Self {
        Self {
            place_id,
            job_id: Some(job_id),
            teleport: false,
        }
    }
}

/// A server job id.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct JobId(String);

impl JobId {
    /// Accepts a bounded, header- and JSON-safe job id.
    ///
    /// Observed job ids are UUID strings. This accepts 1 to 128 printable
    /// ASCII characters excluding whitespace, quotes and backslashes.
    pub fn new(value: impl Into<String>) -> Result<Self, TicketError> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\\'));
        if !valid {
            return Err(TicketError::InvalidTarget);
        }
        Ok(Self(value))
    }

    /// The job id text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One game-server address from the join response.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerConnection {
    /// Host name or IP literal.
    pub address: String,
    /// UDP port.
    pub port: u16,
}

/// The join metadata returned with a place ticket.
///
/// The identity fields are claims from the authenticated Game Join response.
/// The game server remains authoritative. The session id and random seed are
/// session material and are redacted from `Debug`.
#[derive(Default, Eq, PartialEq)]
pub struct PlaceJoin {
    /// The requested place id.
    pub place_id: i64,
    /// The server job id.
    pub job_id: Option<String>,
    /// The authenticated user id claim.
    pub user_id: Option<i64>,
    /// The account name claim.
    pub user_name: Option<String>,
    /// The display name claim.
    pub display_name: Option<String>,
    /// The membership tier claim.
    pub membership_type: Option<String>,
    /// The account age in days.
    pub account_age: Option<i32>,
    /// The avatar/appearance id.
    pub character_appearance_id: Option<i64>,
    /// The universe id.
    pub universe_id: Option<i64>,
    /// Queue position.
    pub queue_position: Option<i32>,
    /// The join script's `PepperId`, a key-derivation selector.
    pub pepper_id: Option<i64>,
    /// The join script's `TokenGenAlgorithm`, a key-derivation selector.
    pub token_gen_algorithm: Option<i64>,
    /// The primary game-server address.
    pub machine_address: Option<String>,
    /// The primary game-server UDP port.
    pub server_port: Option<u16>,
    /// The advertised game-server connections.
    pub server_connections: Vec<ServerConnection>,
    /// The advertised UDMUX endpoints.
    pub udmux_endpoints: Vec<ServerConnection>,
    /// The 16-byte RakNet UDMUX join token (`TokenValue`).
    token_value: Option<Zeroizing<Vec<u8>>>,
    /// The 16-byte RbxTransport/WebTransport join token
    /// (`NetStackTokenValue`).
    netstack_token_value: Option<Zeroizing<Vec<u8>>>,
    /// The RbxTransport port advertised beside the NetStack fields.
    netstack_port: Option<u16>,
    /// The percent-decoded `NetStackConfig` JSON document.
    netstack_config: Option<Zeroizing<String>>,
    /// The parsed RbxTransport edge, or the typed reason an advertised one
    /// cannot be used. `None` means the join does not advertise RbxTransport.
    rbx_transport: Option<Result<RbxTransportJoin, RbxTransportJoinError>>,
    /// The `APIsecurityToken` session JWT the client echoes in `0x90`.
    api_security_token: Option<Zeroizing<String>>,
    /// The Game Join response's top-level `joinTicket` object, as compact
    /// JSON. It is session material: zeroized on drop and redacted in
    /// `Debug`, and it is echoed in the `0x90` document's `__joinTicket`.
    join_ticket: Option<Zeroizing<String>>,
    /// The RCC build string (`RccVersion`), public metadata.
    pub rcc_version: Option<String>,
    /// The place version (`PlaceVersion`), public metadata.
    pub place_version: Option<i64>,
    /// The client public-key document (`ClientPublicKeyData`).
    client_public_key_data: Option<String>,
    /// The server ephemeral public key (`EphemeralEarlyPubKey`).
    ephemeral_early_public_key: Option<String>,
    session_id: Option<Zeroizing<Vec<u8>>>,
    random_seed1: Option<Zeroizing<String>>,
    /// The join-script fields the official client copies verbatim into its
    /// `0x90` document ([`SCRIPT_ECHO_KEYS`]), as a compact JSON object.
    /// Session material (it carries `APIsecurityToken` and `RandomSeed1`):
    /// zeroized on drop and redacted from `Debug`.
    script_echo: Option<Zeroizing<String>>,
    /// The join script's `CountryCode`.
    country_code: Option<String>,
    /// The join script's `RobloxLocale`.
    roblox_locale: Option<String>,
    /// The join script's `IsUnknownOrUnder13`.
    is_unknown_or_under13: Option<bool>,
    /// The decrypted `EncryptedServerFields` JSON, when a caller supplied the
    /// P-256 scalar and the envelope opened.
    ///
    /// The official client merges these values into its join data before the
    /// `0x90` document is serialized and before `0x8A` reads the session id
    /// (`docs/spec/join-ticket-encryption.md` §4.6). This value is session
    /// material: zeroized on drop and redacted from `Debug`.
    server_fields: Option<Zeroizing<String>>,
}

impl PlaceJoin {
    /// The join script's `PepperId` selector, if one was returned.
    pub fn pepper_id(&self) -> Option<i64> {
        self.pepper_id
    }

    /// The join script's `TokenGenAlgorithm` selector, if one was returned.
    pub fn token_gen_algorithm(&self) -> Option<i64> {
        self.token_gen_algorithm
    }

    /// The `SessionId` join response value, if one was returned.
    pub fn session_id(&self) -> Option<&[u8]> {
        self.session_id.as_deref().map(Vec::as_slice)
    }

    /// The 16-byte RakNet UDMUX join token, when the response carried one.
    ///
    /// This is the value the RUPP header's token TLV carries for a RakNet
    /// connection. It is opaque session material: never log or persist it.
    pub fn token_value(&self) -> Option<&[u8]> {
        self.token_value.as_deref().map(Vec::as_slice)
    }

    /// The 16-byte RbxTransport join token (`NetStackTokenValue`).
    pub fn netstack_token_value(&self) -> Option<&[u8]> {
        self.netstack_token_value.as_deref().map(Vec::as_slice)
    }

    /// The advertised RbxTransport port.
    pub fn netstack_port(&self) -> Option<u16> {
        self.netstack_port
    }

    /// The percent-decoded `NetStackConfig` JSON document.
    pub fn netstack_config(&self) -> Option<&str> {
        self.netstack_config.as_deref().map(String::as_str)
    }

    /// The RbxTransport edge parameters of this join.
    ///
    /// `Ok(None)` means the join does not advertise RbxTransport; `Ok(Some)`
    /// carries the parsed endpoint, RUPP token and certificate pins; `Err`
    /// means the join advertised the transport but a required field was
    /// missing or malformed. The token inside is session material and is
    /// redacted by `Debug`.
    pub fn rbx_transport(&self) -> Result<Option<&RbxTransportJoin>, &RbxTransportJoinError> {
        match self.rbx_transport.as_ref() {
            None => Ok(None),
            Some(Ok(join)) => Ok(Some(join)),
            Some(Err(error)) => Err(error),
        }
    }

    /// The session JWT the client echoes in its `0x90` join data.
    ///
    /// This is session material: it is zeroized on drop and never printed.
    pub fn api_security_token(&self) -> Option<&str> {
        self.api_security_token.as_deref().map(String::as_str)
    }

    /// The client's public-key document from the join script.
    pub fn client_public_key_data(&self) -> Option<&str> {
        self.client_public_key_data.as_deref()
    }

    /// The server's ephemeral public key from the join script.
    pub fn ephemeral_early_public_key(&self) -> Option<&str> {
        self.ephemeral_early_public_key.as_deref()
    }

    /// The server's 32-byte RakNet early public key, decoded per
    /// `docs/spec/join-security.md` §2.1.
    ///
    /// `EphemeralEarlyPubKey` wins when present; otherwise the
    /// `ClientPublicKeyData` document's `applications.RakNetEarlyPublicKey`
    /// entry with `id == send` supplies the value. A field that does not
    /// decode to exactly 32 bytes is treated as absent.
    pub fn server_early_public_key(&self) -> Option<[u8; 32]> {
        if let Some(text) = self.ephemeral_early_public_key.as_deref()
            && let Some(key) = decode_base64(text.trim()).and_then(|bytes| bytes.try_into().ok())
        {
            return Some(key);
        }
        early_key_from_document(self.client_public_key_data.as_deref()?)
    }

    /// The key-exchange version the client document advertises (`send`).
    pub fn client_key_exchange_version(&self) -> Option<u16> {
        let value: Value = serde_json::from_str(self.client_public_key_data.as_deref()?).ok()?;
        let send = value
            .get("applications")?
            .get("RakNetEarlyPublicKey")?
            .get("send")?
            .as_i64()?;
        u16::try_from(send).ok()
    }

    /// The server-chosen `RandomSeed1` value, if one was returned.
    pub fn random_seed1(&self) -> Option<&str> {
        self.random_seed1.as_deref().map(String::as_str)
    }

    /// The decrypted server-fields JSON, when one was opened.
    ///
    /// This is session material; callers must not log or persist it.
    pub fn server_fields_json(&self) -> Option<&str> {
        self.server_fields.as_deref().map(String::as_str)
    }

    /// Opens the join ticket's `EncryptedServerFields` with a P-256 scalar.
    ///
    /// On success the plaintext JSON is retained and its known fields are
    /// merged into this join: `SessionId`, `UserId`, `APIsecurityToken` and
    /// the identity/profile values the `0x90` document echoes. The official
    /// client performs the same merge before serializing `0x90`
    /// (`docs/spec/join-ticket-encryption.md` §4.6), which is why `0x8A`'s
    /// session id is the server-supplied value after a successful open.
    ///
    /// The scalar is the caller's local key material; its provenance is OPEN
    /// (spec §5). This method never derives it from the join response and
    /// never logs it.
    pub fn decrypt_server_fields(&mut self, scalar: &[u8; 32]) -> Result<(), TicketError> {
        let ticket_text = self
            .join_ticket
            .as_deref()
            .ok_or(TicketError::MalformedResponse)?;
        let ticket: Value =
            serde_json::from_str(ticket_text).map_err(|_| TicketError::MalformedResponse)?;
        let envelope = ticket
            .get("EncryptedServerFields")
            .ok_or(TicketError::MalformedResponse)?;
        let eph_pub_key = envelope_bytes(envelope, "ephPubKey")?;
        let nonce = envelope_bytes(envelope, "nonce")?;
        let ciphertext = envelope_bytes(envelope, "ciphertext")?;
        let tag = envelope_bytes(envelope, "tag")?;
        let plaintext = decrypt_server_fields(scalar, &eph_pub_key, &nonce, &ciphertext, &tag)
            .map_err(TicketError::JoinTicket)?;
        let value: Value =
            serde_json::from_slice(&plaintext).map_err(|_| TicketError::MalformedResponse)?;
        let object = value.as_object().ok_or(TicketError::MalformedResponse)?;
        self.apply_server_fields(object);
        let text = std::str::from_utf8(&plaintext)
            .map_err(|_| TicketError::MalformedResponse)?
            .to_owned();
        self.server_fields = Some(Zeroizing::new(text));
        Ok(())
    }

    /// Merges the decrypted server fields into the join metadata.
    ///
    /// Only the fields this type keeps are copied. The full decrypted object
    /// stays in [`Self::server_fields_json`] and is merged into the `0x90`
    /// document by [`Self::join_data_json`].
    fn apply_server_fields(&mut self, fields: &Map<String, Value>) {
        if let Some(text) = fields.get("SessionId").and_then(Value::as_str) {
            self.session_id = Some(Zeroizing::new(text.as_bytes().to_vec()));
        }
        if let Some(value) = fields.get("UserId").and_then(Value::as_i64) {
            self.user_id = Some(value);
        }
        if let Some(text) = fields.get("UserName").and_then(Value::as_str) {
            self.user_name = Some(text.to_owned());
        }
        if let Some(text) = fields.get("DisplayName").and_then(Value::as_str) {
            self.display_name = Some(text.to_owned());
        }
        if let Some(text) = fields.get("MembershipType").and_then(Value::as_str) {
            self.membership_type = Some(text.to_owned());
        }
        if let Some(value) = fields.get("AccountAge").and_then(Value::as_i64) {
            self.account_age = i32::try_from(value).ok();
        }
        if let Some(value) = fields.get("CharacterAppearanceId").and_then(Value::as_i64) {
            self.character_appearance_id = Some(value);
        }
        if let Some(value) = fields.get("UniverseId").and_then(Value::as_i64) {
            self.universe_id = Some(value);
        }
        if let Some(value) = fields.get("PlaceVersion").and_then(Value::as_i64) {
            self.place_version = Some(value);
        }
        if let Some(text) = fields.get("APIsecurityToken").and_then(Value::as_str) {
            self.api_security_token = Some(Zeroizing::new(text.to_owned()));
        }
    }

    /// Replaces the session id.
    pub fn with_session_id(mut self, session_id: impl Into<Vec<u8>>) -> Self {
        self.session_id = Some(Zeroizing::new(session_id.into()));
        self
    }

    /// Replaces the server-chosen random seed.
    pub fn with_random_seed1(mut self, seed: impl Into<String>) -> Self {
        self.random_seed1 = Some(Zeroizing::new(seed.into()));
        self
    }

    /// The `0x90` document in the Android client's shape.
    ///
    /// The official Android client sends the join-script fields named in
    /// `SCRIPT_ECHO_KEYS` unchanged, a fixed set of device/client facts, and
    /// the Game Join `joinTicket` object serialized as a JSON *string* under
    /// `__joinTicket`. It sends no place id, session id, platform or product
    /// keys; those travel in `0x8A` (`docs/spec/rtcio-app.md` §8.14).
    pub fn android_join_data_json(&self) -> Vec<u8> {
        let mut map = match self
            .script_echo
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        insert_i64(
            &mut map,
            "CharacterAppearanceId",
            self.character_appearance_id.or(self.user_id),
        );
        map.insert("ClientDeviceRamMegabytes".to_owned(), json!(8192));
        map.insert(
            "ClientJoinData".to_owned(),
            json!(r#"{"LaunchData":"","ReferredByPlayerId":0}"#),
        );
        map.insert("ClientRobloxChannel".to_owned(), json!("production"));
        map.insert(
            "ClientRobloxVersion".to_owned(),
            json!(rbx_net::roblox::ANDROID_CLIENT_VERSION),
        );
        insert_string(&mut map, "CountryRegionCode", self.country_code.as_deref());
        map.insert("GameJoinContext".to_owned(), json!("{}"));
        map.insert("IsTeleportedIn".to_owned(), json!(false));
        if let Some(under13) = self.is_unknown_or_under13 {
            map.insert("IsUnder13".to_owned(), json!(under13));
        }
        if let Some(locale) = self.roblox_locale.as_deref() {
            let locale = locale.to_ascii_lowercase().replace('-', "_");
            map.insert("LocaleId".to_owned(), json!(locale));
            map.insert("LocaleIdInternal".to_owned(), json!(locale));
        }
        map.insert("OsPlatform".to_owned(), json!("Android"));
        map.insert("OsPlatformName".to_owned(), json!("Android"));
        map.insert("PreviousUniverseId".to_owned(), json!(0));
        map.insert("RawJoinData".to_owned(), json!(""));
        map.insert(
            "TextChatRestrictionStatus".to_owned(),
            json!("NotRestricted"),
        );
        map.insert("UdmuxToken".to_owned(), json!(0));
        map.insert(
            "UserAgentStr".to_owned(),
            json!(format!(
                "Mozilla/5.0 (8192MB; 1280x720; 160x160; 1280x720; rustblox) \
                 AppleWebKit/537.36 (KHTML, like Gecko)  ROBLOX Android App {v} Phone \
                 Hybrid()  RobloxApp/{v} (GlobalDist; rustblox)",
                v = "2.748.1527"
            )),
        );
        map.insert("VoiceMutingPlatformType".to_owned(), json!(0));
        map.insert("VrDevice".to_owned(), json!(""));
        if let Some(ticket) = self.join_ticket.as_deref() {
            map.insert("__joinTicket".to_owned(), Value::String(ticket.to_string()));
        }
        // Probe: merge extra top-level fields from a JSON file.
        if let Some(path) = matrix_var("EXTRA_JSON")
            && let Ok(text) = std::fs::read_to_string(path)
            && let Ok(Value::Object(extra)) = serde_json::from_str::<Value>(&text)
        {
            map.extend(extra);
        }
        let mut value = Value::Object(map);
        let bytes = serde_json::to_vec(&value).unwrap_or_default();
        scrub_json(&mut value);
        bytes
    }

    /// The client-claim JSON document for `0x90`.
    ///
    /// Only fields the join response supplied are included. The opaque
    /// `__joinTicket` object is session material: it is carried only in this
    /// document (over the TLS-protected transport) and is zeroized with the
    /// join metadata. The cookie, CSRF tokens, the client assertion and the
    /// security key are never present.
    pub fn join_data_json(&self) -> Vec<u8> {
        let mut map = Map::new();
        map.insert("placeId".to_owned(), json!(self.place_id));
        // The `0x90` document uses the PascalCase names recovered from the
        // client image; the lower-case `placeId` is kept for the legacy
        // join-data readers.
        map.insert("PlaceId".to_owned(), json!(self.place_id));
        map.insert(
            "ClientVersion".to_owned(),
            json!(matrix_client_version(self.rcc_version.as_deref())),
        );
        let (platform, product, _) = join_identity();
        map.insert("Platform".to_owned(), json!(platform));
        map.insert("ProductName".to_owned(), json!(product));
        let join_data = {
            let mut query = format!("placeId={}", self.place_id);
            if let Some(job_id) = self.job_id.as_deref() {
                query.push_str("&gameId=");
                query.push_str(job_id);
            }
            if let Some(user_id) = self.user_id {
                query.push_str("&userId=");
                query.push_str(&user_id.to_string());
            }
            query
        };
        if matrix_var("OMIT_JOINDATA").as_deref() != Some("1") {
            map.insert("joinData".to_owned(), Value::String(join_data));
        }
        insert_string(&mut map, "GameId", self.job_id.as_deref());
        insert_i64(&mut map, "UserId", self.user_id);
        insert_string(&mut map, "UserName", self.user_name.as_deref());
        insert_string(&mut map, "DisplayName", self.display_name.as_deref());
        insert_string(&mut map, "MembershipType", self.membership_type.as_deref());
        insert_i64(&mut map, "AccountAge", self.account_age.map(i64::from));
        insert_i64(
            &mut map,
            "CharacterAppearanceId",
            self.character_appearance_id,
        );
        insert_i64(&mut map, "UniverseId", self.universe_id);
        if let Some(session_id) = self.session_id.as_deref()
            && let Ok(text) = std::str::from_utf8(session_id)
        {
            map.insert("SessionId".to_owned(), Value::String(text.to_owned()));
        }
        insert_string(
            &mut map,
            "RandomSeed1",
            self.random_seed1.as_deref().map(String::as_str),
        );
        insert_string(&mut map, "APIsecurityToken", self.api_security_token());
        insert_string(
            &mut map,
            "JoinTicketAPIsecurityToken",
            self.api_security_token(),
        );
        if matrix_var("OMIT_KEYS").as_deref() != Some("1") {
            insert_string(
                &mut map,
                "ClientPublicKeyData",
                self.client_public_key_data.as_deref(),
            );
            insert_string(
                &mut map,
                "EphemeralEarlyPubKey",
                self.ephemeral_early_public_key.as_deref(),
            );
        }
        insert_string(&mut map, "RccVersion", self.rcc_version.as_deref());
        insert_i64(&mut map, "PlaceVersion", self.place_version);
        // The official builder merges the decrypted server fields into the
        // join data object before serializing it (`0x10583e877`), so
        // server-supplied values win over the join script's copies.
        if let Some(text) = self.server_fields.as_deref()
            && let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(text)
        {
            for (key, value) in fields {
                map.insert(key, value);
            }
        }
        match std::env::var("RUSTBLOX_MATRIX_JOINTICKET").ok().as_deref() {
            Some("omit") => {}
            Some("empty") => {
                map.insert("__joinTicket".to_owned(), Value::Object(Map::new()));
            }
            Some("merge") => {
                // The official client merges the ticket's plaintext fields into
                // the join data and does not echo the base64 blobs.
                if let Some(text) = self.join_ticket.as_deref()
                    && let Ok(Value::Object(ticket)) = serde_json::from_str::<Value>(text)
                    && let Some(scf) = ticket.get("SerializedClientFields").and_then(Value::as_str)
                    && let Some(raw) = decode_base64(scf.trim())
                    && let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(&raw)
                {
                    for (key, value) in fields {
                        map.entry(key).or_insert(value);
                    }
                }
            }
            Some("string" | "scfstring") => {
                if let Some(text) = self.join_ticket.as_deref()
                    && let Ok(Value::Object(ticket)) = serde_json::from_str::<Value>(text)
                {
                    let payload = if std::env::var("RUSTBLOX_MATRIX_JOINTICKET").as_deref()
                        == Ok("scfstring")
                    {
                        ticket
                            .get("SerializedClientFields")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    } else {
                        Some(text.to_owned())
                    };
                    if let Some(payload) = payload {
                        map.insert("__joinTicket".to_owned(), Value::String(payload));
                    }
                }
            }
            Some("scf" | "esf") => {
                if let Some(text) = self.join_ticket.as_deref()
                    && let Ok(Value::Object(mut ticket)) = serde_json::from_str::<Value>(text)
                {
                    let keep =
                        if std::env::var("RUSTBLOX_MATRIX_JOINTICKET").as_deref() == Ok("scf") {
                            "SerializedClientFields"
                        } else {
                            "EncryptedServerFields"
                        };
                    ticket.retain(|key, _| key == keep);
                    map.insert("__joinTicket".to_owned(), Value::Object(ticket));
                }
            }
            _ => {
                if let Some(text) = self.join_ticket.as_deref()
                    && let Ok(ticket) = serde_json::from_str::<Value>(text)
                {
                    map.insert("__joinTicket".to_owned(), ticket);
                }
            }
        }
        let mut value = Value::Object(map);
        let result = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
        scrub_json(&mut value);
        result
    }
}

#[cfg(test)]
impl PlaceJoin {
    /// Builds a join whose only purpose is testing endpoint selection.
    pub(crate) fn for_endpoint_test(
        machine: &str,
        port: u16,
        relay: (&str, u16),
        token: [u8; 16],
    ) -> Self {
        Self {
            place_id: 1,
            machine_address: Some(machine.to_owned()),
            server_port: Some(port),
            udmux_endpoints: vec![ServerConnection {
                address: relay.0.to_owned(),
                port: relay.1,
            }],
            token_value: Some(Zeroizing::new(token.to_vec())),
            ..Self::default()
        }
    }
}

impl fmt::Debug for PlaceJoin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlaceJoin")
            .field("place_id", &self.place_id)
            .field("job_id", &self.job_id)
            .field("user_id", &self.user_id)
            .field("user_name", &self.user_name)
            .field("display_name", &self.display_name)
            .field("membership_type", &self.membership_type)
            .field("account_age", &self.account_age)
            .field("character_appearance_id", &self.character_appearance_id)
            .field("universe_id", &self.universe_id)
            .field("queue_position", &self.queue_position)
            .field("machine_address", &self.machine_address)
            .field("server_port", &self.server_port)
            .field("server_connections", &self.server_connections)
            .field("udmux_endpoints", &self.udmux_endpoints)
            .field("token_value", &"<redacted>")
            .field("netstack_token_value", &"<redacted>")
            .field("netstack_port", &self.netstack_port)
            .field("netstack_config", &"<redacted>")
            .field("rbx_transport", &self.rbx_transport)
            .field("api_security_token", &"<redacted>")
            .field("join_ticket", &"<redacted>")
            .field("server_fields", &"<redacted>")
            .field("rcc_version", &self.rcc_version)
            .field("place_version", &self.place_version)
            .field("client_public_key_data", &self.client_public_key_data)
            .field(
                "ephemeral_early_public_key",
                &self.ephemeral_early_public_key,
            )
            .field("session_id", &"<redacted>")
            .field("random_seed1", &"<redacted>")
            .finish()
    }
}

fn insert_string(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        map.insert(key.to_owned(), Value::String(value.to_owned()));
    }
}

fn insert_i64(map: &mut Map<String, Value>, key: &str, value: Option<i64>) {
    if let Some(value) = value {
        map.insert(key.to_owned(), json!(value));
    }
}

/// Overwrites the initialized bytes of a secret buffer.
fn scrub(bytes: &mut [u8]) {
    zeroize_bytes(bytes);
}

/// Zeroizes every string held by a parsed JSON value.
fn scrub_json(value: &mut Value) {
    match value {
        Value::String(text) => text.zeroize(),
        Value::Array(items) => {
            for item in items {
                scrub_json(item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                scrub_json(item);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// A typed ticket acquisition failure.
///
/// The value contains no cookie, ticket, assertion, token, header, body or
/// URL. `Display` and `Debug` print the variant and its numeric codes only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TicketError {
    /// No credential was supplied.
    NoCredential,
    /// The credential contains bytes that cannot be a cookie value.
    InvalidCredential,
    /// The place target is not valid.
    InvalidTarget,
    /// The service rejected the cookie as missing, expired or revoked.
    Unauthenticated {
        /// The numeric service code, when the body carried one.
        code: Option<u16>,
    },
    /// The CSRF token was rejected after the one allowed retry.
    CsrfRejected,
    /// The auth route requires `RBXAuthenticationNegotiation`.
    MissingNegotiationHeader,
    /// The request was forbidden.
    Forbidden {
        /// The numeric service code, when the body carried one.
        code: Option<u16>,
        /// The classified reason.
        reason: ForbiddenReason,
    },
    /// The request was rejected as malformed.
    RequestRejected {
        /// The numeric service code, when the body carried one.
        code: Option<i32>,
    },
    /// The place refused the join inside an HTTP success.
    PlaceRefused {
        /// The service's numeric join status.
        status: i32,
        /// The classification derived from the response.
        reason: PlaceRefusal,
    },
    /// The service asked us to slow down.
    RateLimited {
        /// The parsed `Retry-After`, when one was present.
        retry_after: Option<Duration>,
    },
    /// The endpoint does not exist.
    EndpointMissing {
        /// The HTTP status.
        status: u16,
    },
    /// A success response was missing required data or was not JSON.
    MalformedResponse,
    /// The join ticket's `EncryptedServerFields` could not be opened.
    JoinTicket(JoinTicketError),
    /// The ticket exceeded the 16 KiB cap.
    TicketTooLarge {
        /// The received length.
        len: usize,
    },
    /// A TLS, DNS, redirect or datagram failure.
    Network,
    /// Bounded retries were exhausted.
    Transient {
        /// The number of attempts made.
        attempts: u8,
    },
}

impl fmt::Display for TicketError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCredential => formatter.write_str("no session credential was supplied"),
            Self::InvalidCredential => formatter.write_str("the session credential is invalid"),
            Self::InvalidTarget => formatter.write_str("the place target is invalid"),
            Self::Unauthenticated { code } => match code {
                Some(code) => write!(formatter, "unauthenticated (service code {code})"),
                None => formatter.write_str("unauthenticated"),
            },
            Self::CsrfRejected => formatter.write_str("the CSRF token was rejected"),
            Self::MissingNegotiationHeader => {
                formatter.write_str("the auth route requires RBXAuthenticationNegotiation")
            }
            Self::Forbidden { code, reason } => match code {
                Some(code) => write!(formatter, "forbidden ({reason:?}, service code {code})"),
                None => write!(formatter, "forbidden ({reason:?})"),
            },
            Self::RequestRejected { code } => match code {
                Some(code) => write!(formatter, "the request was rejected (service code {code})"),
                None => formatter.write_str("the request was rejected"),
            },
            Self::PlaceRefused { status, reason } => {
                write!(
                    formatter,
                    "the place refused the join (status {status}, {reason:?})"
                )
            }
            Self::RateLimited { retry_after } => match retry_after {
                Some(delay) => write!(
                    formatter,
                    "rate limited (retry after {} ms)",
                    delay.as_millis()
                ),
                None => formatter.write_str("rate limited"),
            },
            Self::EndpointMissing { status } => {
                write!(formatter, "the endpoint is missing (HTTP {status})")
            }
            Self::MalformedResponse => formatter.write_str("the service response was malformed"),
            Self::JoinTicket(error) => {
                write!(formatter, "the join ticket could not be opened: {error}")
            }
            Self::TicketTooLarge { len } => write!(
                formatter,
                "the ticket is {len} bytes; the limit is {PLACE_TICKET_MAX_BYTES}"
            ),
            Self::Network => formatter.write_str("the network exchange failed"),
            Self::Transient { attempts } => {
                write!(formatter, "the exchange failed after {attempts} attempts")
            }
        }
    }
}

impl std::error::Error for TicketError {}

/// Why a request was forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForbiddenReason {
    /// The `Origin` was rejected on Game Join.
    Origin,
    /// The referrer was rejected on the auth route.
    Referrer,
    /// The user was invalid on Game Join.
    User,
    /// The service gave no classification.
    Unknown,
}

/// How a non-joining place status is classified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceRefusal {
    /// The place exists but the caller may not join it.
    NotAllowed,
    /// The place was not found.
    NotFound,
    /// The place is restricted.
    Restricted,
    /// The queue is full.
    QueueFull,
    /// The account is banned from the place.
    Banned,
    /// No evidenced classification.
    Unknown,
}

/// A failure while loading the caller-supplied credential.
#[derive(Debug)]
pub enum CredentialError {
    /// Neither a file nor the environment variable supplied a credential.
    NoSource,
    /// The credential file could not be read.
    File {
        /// The file path.
        path: PathBuf,
        /// The I/O error kind.
        kind: io::ErrorKind,
    },
    /// The credential file exceeded [`CREDENTIAL_MAX_BYTES`].
    FileTooLarge {
        /// The file path.
        path: PathBuf,
        /// The configured cap.
        limit: usize,
    },
    /// The supplied value is not a valid single cookie value.
    Invalid {
        /// A description that never contains the credential.
        reason: &'static str,
    },
}

impl fmt::Display for CredentialError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSource => write!(
                formatter,
                "no credential source: pass --credential-file or set {CREDENTIAL_ENV}"
            ),
            Self::File { path, kind } => {
                write!(formatter, "could not read {} ({kind:?})", path.display())
            }
            Self::FileTooLarge { path, limit } => write!(
                formatter,
                "{} is larger than the {limit} byte credential limit",
                path.display()
            ),
            Self::Invalid { reason } => write!(formatter, "invalid credential: {reason}"),
        }
    }
}

impl std::error::Error for CredentialError {}

/// A failure while loading a caller-supplied join ticket scalar.
///
/// The value never contains key bytes; only a path, an I/O kind or a static
/// reason. The key file is an interop hook for a session whose P-256 scalar
/// came from outside the join response
/// (`docs/spec/join-ticket-encryption.md` §5.5).
#[derive(Debug)]
pub enum JoinTicketKeyError {
    /// The key file could not be read.
    File {
        /// The file path.
        path: PathBuf,
        /// The I/O error kind.
        kind: io::ErrorKind,
    },
    /// The key file exceeded the 4 KiB cap.
    FileTooLarge {
        /// The file path.
        path: PathBuf,
        /// The configured cap.
        limit: usize,
    },
    /// The file was neither 32-byte base64 nor 64 hex digits.
    Invalid,
}

impl fmt::Display for JoinTicketKeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { path, kind } => {
                write!(formatter, "could not read {} ({kind:?})", path.display())
            }
            Self::FileTooLarge { path, limit } => write!(
                formatter,
                "{} is larger than the {limit} byte join ticket key limit",
                path.display()
            ),
            Self::Invalid => formatter.write_str(
                "the join ticket key file must hold 32 bytes as base64 or 64 hex digits",
            ),
        }
    }
}

impl std::error::Error for JoinTicketKeyError {}

// ---------------------------------------------------------------------------
// HTTP value types
// ---------------------------------------------------------------------------

/// The HTTP method of a ticket request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// A GET request.
    Get,
    /// A POST request.
    Post,
}

impl Method {
    /// The method's uppercase text.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// Whether a host is on the credential allowlist.
pub fn is_allowed_host(host: &str) -> bool {
    ALLOWED_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

/// An absolute HTTPS URL used by a ticket request.
///
/// The raw text may carry the legacy `ticket=`/`sig=` query. `Debug` and
/// `Display` print the sanitized host and path only.
pub struct TicketUrl {
    raw: String,
    host: String,
    path: String,
    query: Option<String>,
}

impl TicketUrl {
    /// Parses an absolute `https` URL with no user info, port or fragment.
    pub fn parse(raw: impl Into<String>) -> Result<Self, TransportError> {
        let raw = raw.into();
        let rest = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("HTTPS://"))
            .ok_or_else(|| TransportError::new(TransportErrorKind::Protocol, None, None))?;
        if rest.contains('#') {
            return Err(TransportError::new(
                TransportErrorKind::Protocol,
                None,
                None,
            ));
        }
        let (authority, path_and_query) = match rest.find(['/', '?']) {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, "/"),
        };
        if authority.is_empty()
            || authority.contains('@')
            || authority.contains(':')
            || authority.len() > 253
            || !authority
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        {
            return Err(TransportError::new(
                TransportErrorKind::Protocol,
                None,
                None,
            ));
        }
        let host = authority.to_ascii_lowercase();
        if !is_allowed_host(&host) {
            return Err(TransportError::new(
                TransportErrorKind::RedirectRefused,
                Some(&host),
                None,
            ));
        }
        let (path, query) = match path_and_query.split_once('?') {
            Some((path, query)) => (path, Some(query.to_owned())),
            None => (path_and_query, None),
        };
        let path = if path.is_empty() { "/" } else { path };
        if !path.starts_with('/')
            || path
                .bytes()
                .any(|byte| byte < 0x21 || byte == 0x7F || byte == b' ')
        {
            return Err(TransportError::new(
                TransportErrorKind::Protocol,
                Some(&host),
                Some(path),
            ));
        }
        let path = path.to_owned();
        Ok(Self {
            raw,
            host,
            path,
            query,
        })
    }

    /// Builds a URL from an allowlisted host and an absolute path.
    pub fn https(host: &str, path_and_query: &str) -> Result<Self, TransportError> {
        if !is_allowed_host(host) {
            return Err(TransportError::new(
                TransportErrorKind::RedirectRefused,
                Some(host),
                None,
            ));
        }
        let raw = format!("https://{host}{path_and_query}");
        Self::parse(raw)
    }

    /// The lowercased host.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The path without its query string.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The raw URL, which may contain a secret query.
    ///
    /// Do not log the result. The request types never print it.
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// A sanitized rendering safe for a diagnostic sink.
    pub fn sanitized(&self) -> String {
        let mut out = format!("https://{}{}", self.host, self.path);
        if let Some(query) = &self.query {
            out.push('?');
            out.push_str(&sanitize_query(query));
        }
        out
    }

    /// Copies the URL for one request attempt. Every copy is zeroized.
    fn copied(&self) -> Self {
        Self {
            raw: self.raw.clone(),
            host: self.host.clone(),
            path: self.path.clone(),
            query: self.query.clone(),
        }
    }
}

impl fmt::Debug for TicketUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TicketUrl")
            .field("url", &self.sanitized())
            .finish()
    }
}

impl fmt::Display for TicketUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.sanitized())
    }
}

impl Drop for TicketUrl {
    fn drop(&mut self) {
        self.raw.zeroize();
        self.query.zeroize();
    }
}

/// Replaces secret query values with `<redacted>`.
///
/// The names `ticket`, `sig`, `gameinfo`, `authenticationTicket`, `code` and
/// `token`, and any name containing `ticket`, `token`, `key` or `sig`, lose
/// their value. Other parameters and the path are kept for diagnosis.
pub fn sanitize_url(raw: &str) -> String {
    let raw = raw.split('#').next().unwrap_or_default();
    let Some((base, query)) = raw.split_once('?') else {
        return sanitize_component(raw);
    };
    let mut out = sanitize_component(base);
    out.push('?');
    out.push_str(&sanitize_query(query));
    out
}

fn sanitize_query(query: &str) -> String {
    let mut parts = Vec::new();
    for part in query.split('&') {
        let (name, _) = part.split_once('=').unwrap_or((part, ""));
        let lowered = name.to_ascii_lowercase();
        let sensitive = matches!(
            lowered.as_str(),
            "ticket" | "sig" | "gameinfo" | "authenticationticket" | "code" | "token"
        ) || lowered.contains("ticket")
            || lowered.contains("token")
            || lowered.contains("key")
            || lowered.contains("sig");
        if sensitive {
            parts.push(format!("{}=<redacted>", sanitize_component(name)));
        } else {
            parts.push(sanitize_component(part));
        }
    }
    parts.join("&")
}

fn sanitize_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len().min(2048));
    for character in value.chars().take(2048) {
        if character.is_control() {
            out.push('?');
        } else {
            out.push(character);
        }
    }
    out
}

/// A case-insensitive header map.
///
/// Header values may carry secrets and are zeroized when replaced or dropped.
/// `Debug` prints only the number of entries.
#[derive(Default)]
pub struct HeaderMap {
    entries: Vec<(String, String)>,
}

impl HeaderMap {
    /// An empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces a header. The name is compared case-insensitively.
    pub fn insert(&mut self, name: impl Into<String>, value: impl Into<String>) {
        let name = name.into();
        let value = value.into();
        if let Some((_, existing)) = self
            .entries
            .iter_mut()
            .find(|(key, _)| key.eq_ignore_ascii_case(&name))
        {
            existing.zeroize();
            *existing = value;
            return;
        }
        self.entries.push((name, value));
    }

    /// Returns the value of the named header.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether the map carries the named header.
    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Iterates over the stored names and values.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// The number of stored headers.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the map is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl fmt::Debug for HeaderMap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HeaderMap")
            .field("len", &self.entries.len())
            .finish()
    }
}

impl Drop for HeaderMap {
    fn drop(&mut self) {
        for (_, value) in &mut self.entries {
            value.zeroize();
        }
    }
}

/// One HTTP request for the injectable ticket exchange.
///
/// The struct has no `Clone`; its body and header values are zeroized on drop.
/// `Debug` prints only the method, host and path.
pub struct TicketHttpRequest {
    /// The method.
    pub method: Method,
    /// The absolute HTTPS URL.
    pub url: TicketUrl,
    /// The request headers, including the cookie and CSRF token.
    pub headers: HeaderMap,
    /// The request body.
    pub body: Vec<u8>,
    /// The response body cap for this request.
    pub max_body_bytes: usize,
}

impl TicketHttpRequest {
    /// Builds a request with empty headers and body.
    pub fn new(method: Method, url: TicketUrl, max_body_bytes: usize) -> Self {
        Self {
            method,
            url,
            headers: HeaderMap::new(),
            body: Vec::new(),
            max_body_bytes,
        }
    }

    /// Returns a request header's value.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }

    /// Replaces the request body.
    pub fn set_body(&mut self, body: Vec<u8>) {
        self.body = body;
    }
}

impl fmt::Debug for TicketHttpRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TicketHttpRequest")
            .field("method", &self.method)
            .field("host", &self.url.host())
            .field("path", &self.url.path())
            .finish()
    }
}

impl Drop for TicketHttpRequest {
    fn drop(&mut self) {
        scrub(&mut self.body);
        // `TicketUrl` and `HeaderMap` have their own drop glue.
    }
}

/// One HTTP response from the injectable ticket exchange.
///
/// The body and header values are zeroized on drop. `Debug` prints only the
/// status and body length.
pub struct TicketHttpResponse {
    /// The HTTP status.
    pub status: u16,
    /// The response headers.
    pub headers: HeaderMap,
    /// The response body.
    pub body: Vec<u8>,
}

impl TicketHttpResponse {
    /// Builds a response with no headers or body.
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: Vec::new(),
        }
    }

    /// Adds or replaces one header.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name, value);
        self
    }

    /// Replaces the body.
    pub fn with_body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// Returns a response header's value.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }
}

impl fmt::Debug for TicketHttpResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TicketHttpResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

impl Drop for TicketHttpResponse {
    fn drop(&mut self) {
        scrub(&mut self.body);
        // `HeaderMap` has its own drop glue.
    }
}

/// A redacted transport failure.
///
/// It can name a host and a path but never a query string, header or body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError {
    kind: TransportErrorKind,
    host: Option<String>,
    path: Option<String>,
}

impl TransportError {
    /// Builds a redacted transport error.
    pub fn new(kind: TransportErrorKind, host: Option<&str>, path: Option<&str>) -> Self {
        Self {
            kind,
            host: host.map(str::to_owned),
            path: path.map(str::to_owned),
        }
    }

    /// The error classification.
    pub fn kind(&self) -> TransportErrorKind {
        self.kind
    }

    /// The host, when one is known.
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// The path without a query, when one is known.
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// Whether a bounded retry is appropriate.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self.kind,
            TransportErrorKind::Timeout | TransportErrorKind::Connection
        )
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "network {:?}", self.kind)?;
        if let Some(host) = &self.host {
            write!(formatter, " while requesting {host}")?;
        }
        if let Some(path) = &self.path {
            write!(formatter, "{path}")?;
        }
        Ok(())
    }
}

impl std::error::Error for TransportError {}

/// A transport failure classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportErrorKind {
    /// The exchange or connect timed out.
    Timeout,
    /// A connection or DNS failure.
    Connection,
    /// A TLS or certificate failure.
    Tls,
    /// A malformed request or response.
    Protocol,
    /// The response body exceeded the request's cap.
    BodyTooLarge,
    /// A redirect target was refused.
    RedirectRefused,
}

/// The injectable HTTP exchange behind the live provider.
///
/// Implementations perform one exchange and return the response even for
/// non-2xx statuses. They must not follow redirects, persist cookies or log
/// request material.
pub trait TicketHttp {
    /// Executes one request.
    fn execute(&mut self, request: TicketHttpRequest)
    -> Result<TicketHttpResponse, TransportError>;
}

/// The production `ureq` exchange.
///
/// The agent uses a 10 second connect timeout, a 30 second whole-exchange
/// timeout, no cookie jar and no automatic redirects. Requests to a host
/// outside the allowlist are refused before they are sent.
pub struct UreqTicketHttp {
    agent: ureq::Agent,
}

impl UreqTicketHttp {
    /// Builds the production exchange.
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirects(0)
            .build();
        Self { agent }
    }
}

impl Default for UreqTicketHttp {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for UreqTicketHttp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UreqTicketHttp")
    }
}

impl TicketHttp for UreqTicketHttp {
    fn execute(
        &mut self,
        request: TicketHttpRequest,
    ) -> Result<TicketHttpResponse, TransportError> {
        let host = request.url.host().to_owned();
        let path = request.url.path().to_owned();
        if !is_allowed_host(&host) {
            return Err(TransportError::new(
                TransportErrorKind::RedirectRefused,
                Some(&host),
                Some(&path),
            ));
        }
        let max_body_bytes = request.max_body_bytes;
        let method = request.method;
        let mut call = match method {
            Method::Get => self.agent.get(request.url.as_str()),
            Method::Post => self.agent.post(request.url.as_str()),
        };
        for (name, value) in request.headers.iter() {
            if !valid_header_name(name) || !valid_header_value(value) {
                return Err(TransportError::new(
                    TransportErrorKind::Protocol,
                    Some(&host),
                    Some(&path),
                ));
            }
            call = call.set(name, value);
        }
        let result = match method {
            Method::Get => call.call(),
            Method::Post => call.send_bytes(&request.body),
        };
        let response = match result {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(error)) => {
                let kind = match error.kind() {
                    ureq::ErrorKind::Dns
                    | ureq::ErrorKind::ConnectionFailed
                    | ureq::ErrorKind::Io => TransportErrorKind::Connection,
                    ureq::ErrorKind::TooManyRedirects => TransportErrorKind::RedirectRefused,
                    ureq::ErrorKind::InsecureRequestHttpsOnly => TransportErrorKind::Tls,
                    _ => TransportErrorKind::Protocol,
                };
                return Err(TransportError::new(kind, Some(&host), Some(&path)));
            }
        };
        let status = response.status();
        let mut headers = HeaderMap::new();
        for name in response.headers_names() {
            if let Some(value) = response.header(&name) {
                headers.insert(name, value);
            }
        }
        let mut body = Vec::new();
        response
            .into_reader()
            .take(max_body_bytes.saturating_add(1) as u64)
            .read_to_end(&mut body)
            .map_err(|_| {
                TransportError::new(TransportErrorKind::Protocol, Some(&host), Some(&path))
            })?;
        if body.len() > max_body_bytes {
            return Err(TransportError::new(
                TransportErrorKind::BodyTooLarge,
                Some(&host),
                Some(&path),
            ));
        }
        Ok(TicketHttpResponse {
            status,
            headers,
            body,
        })
    }
}

fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn valid_header_value(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte == b'\t' || (0x20..=0x7E).contains(&byte))
}

// ---------------------------------------------------------------------------
// Clock
// ---------------------------------------------------------------------------

/// The injectable clock used for backoff and ticket freshness.
pub trait TicketClock {
    /// The current time in milliseconds.
    fn now_millis(&self) -> u64;

    /// Sleeps for the given duration. Tests record the request instead.
    fn sleep(&mut self, duration: Duration);
}

/// The production monotonic-enough wall clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemTicketClock;

impl TicketClock for SystemTicketClock {
    fn now_millis(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

// ---------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------

/// One sanitized observation emitted by the live provider.
///
/// Only the method, host, path, status and attempt count are carried. The
/// query, headers, body and all secret values are absent by construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketTrace {
    /// The request method.
    pub method: Method,
    /// The requested host.
    pub host: String,
    /// The path without a query.
    pub path: String,
    /// The response status, when a response arrived.
    pub status: Option<u16>,
    /// The one-based attempt number.
    pub attempt: u8,
}

/// A sink for safe diagnostic trace lines.
///
/// The provider never passes a request or response value to an observer.
pub trait TicketObserver {
    /// Receives one sanitized attempt event.
    fn observe(&mut self, trace: &TicketTrace);
}

/// The only authentication seam the join pipeline sees.
pub trait TicketProvider {
    /// Acquires one fresh place ticket for one join attempt.
    ///
    /// Implementations never retain `credential` beyond this call, never
    /// persist the ticket and never perform a login or a challenge solve.
    fn place_ticket(
        &mut self,
        credential: &SessionCredential,
        target: &PlaceTarget,
    ) -> Result<PlaceTicket, TicketError>;
}

/// The production ticket provider over an injectable exchange and clock.
///
/// It owns the CSRF cache, the retry policy and the freshness timestamp. It
/// performs only the requests of `docs/spec/auth-ticket.md` section 4: the
/// Game Join request, the optional join-script fetch, the optional client
/// assertion and the optional account ticket request. It never calls a login,
/// sign-up, redeem or challenge endpoint.
pub struct LiveTicketProvider<H: TicketHttp, C: TicketClock> {
    http: H,
    clock: C,
    csrf: CsrfCache,
    user_agent: String,
    browser_headers: bool,
    max_attempts: u8,
    observer: Option<Box<dyn TicketObserver>>,
}

impl<H: TicketHttp, C: TicketClock> fmt::Debug for LiveTicketProvider<H, C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LiveTicketProvider")
    }
}

impl<H: TicketHttp, C: TicketClock> LiveTicketProvider<H, C> {
    /// Builds a provider with the production policy defaults.
    pub fn new(http: H, clock: C) -> Self {
        Self {
            http,
            clock,
            csrf: CsrfCache::default(),
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            browser_headers: true,
            max_attempts: DEFAULT_ATTEMPTS,
            observer: None,
        }
    }

    /// Replaces the user agent.
    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self
    }

    /// Enables or disables the fixed `Origin`/`Referer` headers.
    pub fn with_browser_headers(mut self, enabled: bool) -> Self {
        self.browser_headers = enabled;
        self
    }

    /// Sets the attempt cap for transient failures. Zero is treated as one.
    pub fn with_max_attempts(mut self, attempts: u8) -> Self {
        self.max_attempts = attempts.max(1);
        self
    }

    /// Installs a sanitized trace observer.
    pub fn with_observer(mut self, observer: Box<dyn TicketObserver>) -> Self {
        self.observer = Some(observer);
        self
    }

    /// The exchange, for tests and diagnostics.
    pub fn http(&self) -> &H {
        &self.http
    }

    /// The clock, for tests and diagnostics.
    pub fn clock(&self) -> &C {
        &self.clock
    }

    /// Obtains one account authentication ticket.
    ///
    /// This stage is optional and is never used for a direct place join. The
    /// assertion request is best effort: a failure downgrades the ticket body
    /// to `{}` instead of aborting. The returned ticket is zeroized on drop.
    pub fn account_ticket(
        &mut self,
        credential: &SessionCredential,
    ) -> Result<AccountTicket, TicketError> {
        if credential.is_empty() {
            return Err(TicketError::NoCredential);
        }
        self.csrf.scope(credential.digest());
        let assertion = self.client_assertion(credential);
        let body = match assertion {
            Some(mut assertion) => {
                let Some(text) = std::str::from_utf8(&assertion).ok() else {
                    scrub(&mut assertion);
                    return Err(TicketError::MalformedResponse);
                };
                let mut escaped =
                    serde_json::to_vec(text).map_err(|_| TicketError::MalformedResponse)?;
                let mut body = b"{\"clientAssertion\":".to_vec();
                body.extend_from_slice(&escaped);
                body.push(b'}');
                scrub(&mut escaped);
                scrub(&mut assertion);
                body
            }
            None => b"{}".to_vec(),
        };
        let url = TicketUrl::https("auth.roblox.com", "/v1/authentication-ticket")
            .map_err(|_| TicketError::Network)?;
        let spec = RequestSpec {
            method: Method::Post,
            url,
            body,
            max_body_bytes: JSON_BODY_MAX_BYTES,
            route: Route::AuthTicket,
        };
        let response = self.dispatch(&spec, credential)?;
        if response.status != 200 {
            return Err(TicketError::MalformedResponse);
        }
        let Some(ticket) = response.header("rbx-authentication-ticket") else {
            return Err(TicketError::MalformedResponse);
        };
        let mut ticket = ticket.as_bytes().to_vec();
        if let Err(error) = validate_ticket_bytes(&ticket, ACCOUNT_TICKET_MAX_BYTES) {
            scrub(&mut ticket);
            return Err(error);
        }
        Ok(AccountTicket { bytes: ticket })
    }

    fn client_assertion(&mut self, credential: &SessionCredential) -> Option<Vec<u8>> {
        let url = TicketUrl::https("auth.roblox.com", "/v1/client-assertion").ok()?;
        let spec = RequestSpec {
            method: Method::Get,
            url,
            body: Vec::new(),
            max_body_bytes: JSON_BODY_MAX_BYTES,
            route: Route::Assertion,
        };
        let response = self.dispatch(&spec, credential).ok()?;
        if response.status != 200 {
            return None;
        }
        let mut value: Value = serde_json::from_slice(&response.body).ok()?;
        let assertion = value
            .get("clientAssertion")
            .and_then(Value::as_str)
            .map(|text| text.as_bytes().to_vec());
        scrub_json(&mut value);
        let assertion = assertion?;
        if assertion.is_empty() || assertion.len() > CLIENT_ASSERTION_MAX_BYTES {
            return None;
        }
        if assertion
            .iter()
            .any(|byte| matches!(*byte, 0 | b'\r' | b'\n'))
        {
            return None;
        }
        Some(assertion)
    }

    fn dispatch(
        &mut self,
        spec: &RequestSpec,
        credential: &SessionCredential,
    ) -> Result<TicketHttpResponse, TicketError> {
        let mut url = spec.url.copied();
        let mut csrf_retried = false;
        let mut transient_attempts = 0u8;
        let mut redirects = 0u8;
        let mut attempt = 0u8;
        loop {
            attempt = attempt.saturating_add(1);
            let request = self.build_request(spec, credential, &url)?;
            self.observe(&request, None, attempt);
            let host = url.host().to_owned();
            let path = url.path().to_owned();
            let response = match self.http.execute(request) {
                Ok(response) => response,
                Err(error) => {
                    if error.kind() == TransportErrorKind::BodyTooLarge {
                        return Err(TicketError::MalformedResponse);
                    }
                    if error.is_retryable() && transient_attempts + 1 < self.max_attempts {
                        let delay = backoff(transient_attempts);
                        transient_attempts += 1;
                        self.clock.sleep(delay);
                        continue;
                    }
                    return if error.is_retryable() {
                        Err(TicketError::Transient {
                            attempts: transient_attempts.saturating_add(1),
                        })
                    } else {
                        Err(TicketError::Network)
                    };
                }
            };
            self.observe_response(spec.method, &host, &path, response.status, attempt);
            if response.body.len() > spec.max_body_bytes {
                return Err(TicketError::MalformedResponse);
            }
            let status = response.status;
            match status {
                200..=299 => return Ok(response),
                307 | 308 => {
                    if redirects >= MAX_REDIRECTS {
                        return Err(TicketError::Network);
                    }
                    let Some(location) = response.header("location") else {
                        return Err(TicketError::Network);
                    };
                    let target =
                        TicketUrl::parse(location.to_owned()).map_err(|_| TicketError::Network)?;
                    if !is_allowed_host(target.host()) {
                        return Err(TicketError::Network);
                    }
                    url = target;
                    redirects += 1;
                    continue;
                }
                301..=303 => return Err(TicketError::Network),
                401 => {
                    self.csrf.clear();
                    let code = service_code(&response.body).and_then(code_u16);
                    return Err(TicketError::Unauthenticated { code });
                }
                403 => {
                    if spec.route.supports_csrf()
                        && let Some(token) = response.header(CSRF_RESPONSE_HEADER)
                    {
                        if token.is_empty()
                            || token.len() > CSRF_TOKEN_MAX_BYTES
                            || token.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n'))
                        {
                            return Err(TicketError::MalformedResponse);
                        }
                        if csrf_retried {
                            return Err(TicketError::CsrfRejected);
                        }
                        self.csrf.store(&host, token.as_bytes().to_vec())?;
                        csrf_retried = true;
                        continue;
                    }
                    let code = service_code(&response.body);
                    return Err(classify_forbidden(spec.route, code));
                }
                400 => {
                    let code = service_code(&response.body);
                    if spec.route == Route::AuthTicket && code == Some(1) {
                        return Err(TicketError::MissingNegotiationHeader);
                    }
                    return Err(TicketError::RequestRejected {
                        code: code.and_then(code_i32),
                    });
                }
                404 => {
                    return Err(TicketError::EndpointMissing { status: 404 });
                }
                429 => {
                    let retry_after = response
                        .header("retry-after")
                        .and_then(|value| parse_retry_after(value, self.clock.now_millis()));
                    let attempts = transient_attempts.saturating_add(1);
                    if attempts >= self.max_attempts {
                        return Err(TicketError::RateLimited { retry_after });
                    }
                    let delay = retry_after.unwrap_or_else(|| backoff(transient_attempts));
                    transient_attempts += 1;
                    self.clock.sleep(delay);
                    continue;
                }
                500..=599 => {
                    let attempts = transient_attempts.saturating_add(1);
                    if attempts >= self.max_attempts {
                        return Err(TicketError::Transient { attempts });
                    }
                    let delay = backoff(transient_attempts);
                    transient_attempts += 1;
                    self.clock.sleep(delay);
                    continue;
                }
                _ => {
                    let code = service_code(&response.body).and_then(code_i32);
                    return Err(TicketError::RequestRejected { code });
                }
            }
        }
    }

    fn build_request(
        &self,
        spec: &RequestSpec,
        credential: &SessionCredential,
        url: &TicketUrl,
    ) -> Result<TicketHttpRequest, TicketError> {
        let cookie =
            std::str::from_utf8(credential.expose()).map_err(|_| TicketError::InvalidCredential)?;
        let mut request = TicketHttpRequest::new(spec.method, url.copied(), spec.max_body_bytes);
        request
            .headers
            .insert("Cookie", format!(".ROBLOSECURITY={cookie}"));
        let user_agent = if spec.route == Route::GameJoin {
            GAME_JOIN_USER_AGENT
        } else {
            self.user_agent.as_str()
        };
        request.headers.insert("User-Agent", user_agent.to_owned());
        request.headers.insert("Accept", "application/json");
        if spec.method == Method::Post {
            request.headers.insert("Content-Type", "application/json");
        }
        if self.browser_headers {
            request.headers.insert("Origin", ORIGIN);
            request.headers.insert("Referer", REFERER);
        }
        if spec.route == Route::AuthTicket {
            request.headers.insert("RBXAuthenticationNegotiation", "1");
        }
        if spec.route.supports_csrf()
            && let Some(token) = self.csrf.get(url.host())
        {
            request.headers.insert(
                CSRF_REQUEST_HEADER,
                std::str::from_utf8(token).map_err(|_| TicketError::MalformedResponse)?,
            );
        }
        request.set_body(spec.body.clone());
        Ok(request)
    }

    fn observe(&mut self, request: &TicketHttpRequest, status: Option<u16>, attempt: u8) {
        if let Some(observer) = self.observer.as_mut() {
            observer.observe(&TicketTrace {
                method: request.method,
                host: request.url.host().to_owned(),
                path: request.url.path().to_owned(),
                status,
                attempt,
            });
        }
    }

    fn observe_response(
        &mut self,
        method: Method,
        host: &str,
        path: &str,
        status: u16,
        attempt: u8,
    ) {
        if let Some(observer) = self.observer.as_mut() {
            observer.observe(&TicketTrace {
                method,
                host: host.to_owned(),
                path: path.to_owned(),
                status: Some(status),
                attempt,
            });
        }
    }

    fn fetch_join_script(
        &mut self,
        raw_url: &str,
        credential: &SessionCredential,
    ) -> Result<Value, TicketError> {
        let url = TicketUrl::parse(raw_url.to_owned()).map_err(|_| TicketError::Network)?;
        if !is_allowed_host(url.host()) {
            return Err(TicketError::Network);
        }
        let spec = RequestSpec {
            method: Method::Get,
            url,
            body: Vec::new(),
            max_body_bytes: JOIN_SCRIPT_MAX_BYTES,
            route: Route::JoinScript,
        };
        let response = self.dispatch(&spec, credential)?;
        if response.status != 200 {
            return Err(TicketError::MalformedResponse);
        }
        let script = strip_join_signature(&response.body)?;
        serde_json::from_slice(script).map_err(|_| TicketError::MalformedResponse)
    }
}

impl<H: TicketHttp, C: TicketClock> TicketProvider for LiveTicketProvider<H, C> {
    fn place_ticket(
        &mut self,
        credential: &SessionCredential,
        target: &PlaceTarget,
    ) -> Result<PlaceTicket, TicketError> {
        if credential.is_empty() {
            return Err(TicketError::NoCredential);
        }
        if target.place_id <= 0 {
            return Err(TicketError::InvalidTarget);
        }
        self.csrf.scope(credential.digest());
        let (path, body) = gamejoin_request(target)?;
        let url =
            TicketUrl::https("gamejoin.roblox.com", &path).map_err(|_| TicketError::Network)?;
        let spec = RequestSpec {
            method: Method::Post,
            url,
            body,
            max_body_bytes: JSON_BODY_MAX_BYTES,
            route: Route::GameJoin,
        };
        let response = self.dispatch(&spec, credential)?;
        if response.status != 200 {
            return Err(TicketError::MalformedResponse);
        }
        let mut value: Value =
            serde_json::from_slice(&response.body).map_err(|_| TicketError::MalformedResponse)?;
        let outcome = (|| {
            let status = value
                .get("status")
                .and_then(Value::as_i64)
                .and_then(|status| i32::try_from(status).ok())
                .ok_or(TicketError::MalformedResponse)?;
            if status != 2 {
                return Err(place_refused(status, &value));
            }
            let top_level_job = value.get("jobId").and_then(Value::as_str);
            let queue_position = value
                .get("queuePosition")
                .and_then(Value::as_i64)
                .and_then(|position| i32::try_from(position).ok());
            let (ticket, join) = match value.get("joinScript") {
                Some(script) if !script.is_null() => place_ticket_from_script(
                    script,
                    value.get("joinTicket"),
                    target,
                    top_level_job,
                    queue_position,
                )?,
                _ => {
                    let Some(url) = value.get("joinScriptUrl").and_then(Value::as_str) else {
                        return Err(TicketError::MalformedResponse);
                    };
                    let url = url.to_owned();
                    let mut script = self.fetch_join_script(&url, credential)?;
                    let result = place_ticket_from_script(
                        &script,
                        script.get("joinTicket"),
                        target,
                        top_level_job,
                        queue_position,
                    );
                    scrub_json(&mut script);
                    result?
                }
            };
            Ok(PlaceTicket::acquired(ticket, join, self.clock.now_millis()))
        })();
        scrub_json(&mut value);
        outcome
    }
}

fn gamejoin_request(target: &PlaceTarget) -> Result<(String, Vec<u8>), TicketError> {
    let mut map = Map::new();
    map.insert("placeId".to_owned(), json!(target.place_id));
    map.insert("isTeleport".to_owned(), json!(target.teleport));
    map.insert("browserTrackerId".to_owned(), json!(0));
    let path = match &target.job_id {
        Some(job_id) => {
            map.insert("gameId".to_owned(), json!(job_id.as_str()));
            "/v1/join-game-instance"
        }
        None => "/v1/join-game",
    };
    let body =
        serde_json::to_vec(&Value::Object(map)).map_err(|_| TicketError::MalformedResponse)?;
    Ok((path.to_owned(), body))
}

fn place_refused(status: i32, value: &Value) -> TicketError {
    let reason = value
        .get("statusData")
        .and_then(|data| data.get("creatorExperienceBan"))
        .filter(|ban| !ban.is_null())
        .map(|_| PlaceRefusal::Banned)
        .unwrap_or(PlaceRefusal::Unknown);
    TicketError::PlaceRefused { status, reason }
}

fn place_ticket_from_script(
    script: &Value,
    join_ticket: Option<&Value>,
    target: &PlaceTarget,
    top_level_job: Option<&str>,
    queue_position: Option<i32>,
) -> Result<(Vec<u8>, PlaceJoin), TicketError> {
    let Some(ticket) = script.get("ClientTicket").and_then(Value::as_str) else {
        return Err(TicketError::MalformedResponse);
    };
    let mut ticket = ticket.as_bytes().to_vec();
    if let Err(error) = validate_ticket_bytes(&ticket, PLACE_TICKET_MAX_BYTES) {
        scrub(&mut ticket);
        return Err(error);
    }
    if let Some(place_id) = json_i64(script, "PlaceId")
        && place_id != target.place_id
    {
        scrub(&mut ticket);
        return Err(TicketError::MalformedResponse);
    }
    let job_id = json_string(script, "GameId")
        .or_else(|| top_level_job.map(str::to_owned))
        .filter(|job| !job.is_empty());
    let session_id = json_string(script, "SessionId")
        .map(String::into_bytes)
        .map(Zeroizing::new);
    if let Some(session_id) = &session_id
        && (session_id.is_empty()
            || session_id.len() > 8 * 1024
            || session_id
                .iter()
                .any(|byte| matches!(*byte, 0 | b'\r' | b'\n')))
    {
        return Err(TicketError::MalformedResponse);
    }
    let random_seed1 = script
        .get("RandomSeed1")
        .and_then(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.as_i64().map(|n| n.to_string()))
        })
        .map(Zeroizing::new);
    let join = PlaceJoin {
        place_id: target.place_id,
        job_id,
        user_id: json_i64(script, "UserId"),
        user_name: json_string(script, "UserName"),
        display_name: json_string(script, "DisplayName"),
        membership_type: json_string(script, "MembershipType"),
        account_age: json_i64(script, "AccountAge").and_then(|age| i32::try_from(age).ok()),
        character_appearance_id: json_i64(script, "CharacterAppearanceId")
            .or_else(|| json_i64(script, "characterAppearanceId")),
        universe_id: json_i64(script, "UniverseId"),
        queue_position,
        pepper_id: json_i64(script, "PepperId"),
        token_gen_algorithm: json_i64(script, "TokenGenAlgorithm"),
        machine_address: json_string(script, "MachineAddress"),
        server_port: json_u16(script, "ServerPort"),
        server_connections: parse_connections(script.get("ServerConnections")),
        udmux_endpoints: parse_connections(script.get("UdmuxEndpoints")),
        token_value: json_base64(script, "TokenValue", 16).map(Zeroizing::new),
        netstack_token_value: json_base64(script, "NetStackTokenValue", 16).map(Zeroizing::new),
        netstack_port: json_u16(script, "NetStackPort"),
        netstack_config: json_string(script, "NetStackConfig")
            .map(|text| percent_decode(&text))
            .filter(|text| !text.is_empty())
            .map(Zeroizing::new),
        rbx_transport: match RbxTransportJoin::from_script(script) {
            Ok(None) => None,
            Ok(Some(join)) => Some(Ok(join)),
            Err(error) => Some(Err(error)),
        },
        api_security_token: json_string(script, "APIsecurityToken").map(Zeroizing::new),
        join_ticket: join_ticket
            .filter(|ticket| !ticket.is_null())
            .map(|ticket| {
                let mut value = ticket.clone();
                let text = serde_json::to_string(&value).unwrap_or_default();
                scrub_json(&mut value);
                Zeroizing::new(text)
            }),
        rcc_version: json_string(script, "RccVersion"),
        place_version: json_i64(script, "PlaceVersion"),
        client_public_key_data: json_string(script, "ClientPublicKeyData"),
        ephemeral_early_public_key: json_string(script, "EphemeralEarlyPubKey")
            .map(|text| percent_decode(&text)),
        session_id,
        random_seed1,
        script_echo: script_echo(script),
        country_code: json_string(script, "CountryCode"),
        roblox_locale: json_string(script, "RobloxLocale"),
        is_unknown_or_under13: script.get("IsUnknownOrUnder13").and_then(Value::as_bool),
        server_fields: None,
    };
    Ok((ticket, join))
}

/// The join-script keys the Android client copies into its `0x90` document
/// unchanged, observed on its live joins (`docs/spec/rtcio-app.md` §8.14).
/// `AgeChecked` is copied as a decimal string.
const SCRIPT_ECHO_KEYS: [&str; 24] = [
    "APIsecurityToken",
    "AccountAge",
    "AgeChecked",
    "CharacterAppearance",
    "DisplayName",
    "DomainUserId",
    "FollowUserId",
    "GameChatType",
    "HasRobloxSubscription",
    "HasVerifiedBadge",
    "MatchmakingAttributes",
    "MembershipType",
    "PartyId",
    "PrivateServerID",
    "PrivateServerOwnerID",
    "RandomSeed1",
    "Rm3Tier0CadenceSeconds",
    "ServerClaimedTime",
    "SuperSafeChat",
    "UserId",
    "UserIdMode",
    "UserName",
    "VerifiedAMP",
    "WhoCanWhisperChatWithMeInExperiences",
];

fn script_echo(script: &Value) -> Option<Zeroizing<String>> {
    let mut map = Map::new();
    for key in SCRIPT_ECHO_KEYS {
        let Some(value) = script.get(key) else {
            continue;
        };
        let value = match (key, value) {
            ("AgeChecked", Value::Number(number)) => Value::String(number.to_string()),
            _ => value.clone(),
        };
        map.insert(key.to_owned(), value);
    }
    if map.is_empty() {
        return None;
    }
    let mut value = Value::Object(map);
    let text = serde_json::to_string(&value).ok();
    scrub_json(&mut value);
    text.map(Zeroizing::new)
}

fn validate_ticket_bytes(ticket: &[u8], cap: usize) -> Result<(), TicketError> {
    if ticket.is_empty() {
        return Err(TicketError::MalformedResponse);
    }
    if ticket.len() > cap {
        return Err(TicketError::TicketTooLarge { len: ticket.len() });
    }
    if ticket.iter().any(|byte| matches!(*byte, 0 | b'\r' | b'\n')) {
        return Err(TicketError::MalformedResponse);
    }
    Ok(())
}

fn strip_join_signature(body: &[u8]) -> Result<&[u8], TicketError> {
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    let body = trim_ascii_whitespace(body);
    let Some(rest) = body.strip_prefix(b"--rbxsig%") else {
        return Ok(body);
    };
    let Some(end) = rest.iter().position(|byte| *byte == b'%') else {
        return Err(TicketError::MalformedResponse);
    };
    Ok(&rest[end + 1..])
}

fn trim_ascii_whitespace(mut bytes: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = bytes {
        if !first.is_ascii_whitespace() {
            break;
        }
        bytes = rest;
    }
    while let [rest @ .., last] = bytes {
        if !last.is_ascii_whitespace() {
            break;
        }
        bytes = rest;
    }
    bytes
}

fn json_i64(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_u64().and_then(|number| i64::try_from(number).ok()))
    })
}

fn json_u16(value: &Value, key: &str) -> Option<u16> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|number| u16::try_from(number).ok())
}

fn json_string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Decodes a standard-base64 join-script field with an exact length.
///
/// The 16-byte token fields are opaque bytes; a value that does not decode to
/// exactly `length` bytes is treated as absent rather than guessed at.
fn json_base64(value: &Value, key: &str, length: usize) -> Option<Vec<u8>> {
    let text = value.get(key).and_then(Value::as_str)?;
    let decoded = decode_base64(text)?;
    (decoded.len() == length).then_some(decoded)
}

/// Extracts the server's early public key from `ClientPublicKeyData`.
///
/// The document nests it under `applications.RakNetEarlyPublicKey`; the entry
/// matching the document's `send` id (and marked allowed, when the flag is
/// present) carries a base64 value that must decode to 32 bytes.
fn early_key_from_document(text: &str) -> Option<[u8; 32]> {
    let value: Value = serde_json::from_str(text).ok()?;
    let application = value.get("applications")?.get("RakNetEarlyPublicKey")?;
    let send = application.get("send").and_then(Value::as_i64)?;
    let versions = application.get("versions")?.as_array()?;
    for entry in versions {
        if entry.get("id").and_then(Value::as_i64) != Some(send) {
            continue;
        }
        if entry.get("allowed").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let value = entry.get("value").and_then(Value::as_str)?;
        return decode_base64(value).and_then(|bytes| bytes.try_into().ok());
    }
    None
}

/// Reads one non-empty base64 field of `EncryptedServerFields`.
///
/// The official extractor requires every one of the four fields to be a
/// non-empty string (`0x10583b7dc`); a missing or empty field is a parse
/// error, not a decrypt attempt.
fn envelope_bytes(envelope: &Value, key: &str) -> Result<Vec<u8>, TicketError> {
    let text = envelope
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .ok_or(TicketError::MalformedResponse)?;
    decode_base64(text).ok_or(TicketError::MalformedResponse)
}

/// Decodes standard base64 (RFC 4648 alphabet, optional `=` padding).
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    if bytes.len() > 4096 || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let pad = chunk.iter().rev().take_while(|byte| **byte == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut groups = [0u8; 4];
        for (index, byte) in chunk.iter().enumerate() {
            groups[index] = if *byte == b'=' {
                if index + pad < 4 {
                    return None;
                }
                0
            } else {
                value(*byte)?
            };
        }
        let bits = (u32::from(groups[0]) << 18)
            | (u32::from(groups[1]) << 12)
            | (u32::from(groups[2]) << 6)
            | u32::from(groups[3]);
        out.push((bits >> 16) as u8);
        if pad < 2 {
            out.push((bits >> 8) as u8);
        }
        if pad < 1 {
            out.push(bits as u8);
        }
    }
    Some(out)
}

/// Replaces `%XX` escapes and leaves everything else unchanged.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = |byte: u8| -> Option<u8> {
                match byte {
                    b'0'..=b'9' => Some(byte - b'0'),
                    b'a'..=b'f' => Some(byte - b'a' + 10),
                    b'A'..=b'F' => Some(byte - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                out.push(char::from(high << 4 | low));
                index += 3;
                continue;
            }
        }
        out.push(char::from(bytes[index]));
        index += 1;
    }
    out
}

fn parse_connections(value: Option<&Value>) -> Vec<ServerConnection> {
    let Some(entries) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    entries
        .iter()
        .take(8)
        .filter_map(|entry| {
            let address = entry
                .get("Address")
                .or_else(|| entry.get("address"))
                .and_then(Value::as_str)?
                .to_owned();
            let port = entry
                .get("Port")
                .or_else(|| entry.get("port"))
                .and_then(Value::as_u64)
                .and_then(|port| u16::try_from(port).ok())?;
            if address.is_empty() {
                return None;
            }
            Some(ServerConnection { address, port })
        })
        .collect()
}

fn service_code(body: &[u8]) -> Option<i64> {
    let value: Value = serde_json::from_slice(body).ok()?;
    value
        .get("errors")?
        .as_array()?
        .first()?
        .get("code")?
        .as_i64()
}

fn code_u16(code: i64) -> Option<u16> {
    u16::try_from(code).ok()
}

fn code_i32(code: i64) -> Option<i32> {
    i32::try_from(code).ok()
}

fn classify_forbidden(route: Route, code: Option<i64>) -> TicketError {
    let reason = match (route, code) {
        (Route::AuthTicket, Some(2)) => ForbiddenReason::Referrer,
        (Route::GameJoin, Some(1)) => ForbiddenReason::Origin,
        (Route::GameJoin, Some(2)) => {
            return TicketError::Unauthenticated {
                code: code.and_then(code_u16),
            };
        }
        (_, Some(0)) if route.supports_csrf() => return TicketError::CsrfRejected,
        _ => ForbiddenReason::Unknown,
    };
    TicketError::Forbidden {
        code: code.and_then(code_u16),
        reason,
    }
}

fn backoff(attempt: u8) -> Duration {
    let millis = 1000u64 << u32::from(attempt.min(5));
    Duration::from_millis(millis.min(30_000))
}

fn parse_retry_after(value: &str, now_ms: u64) -> Option<Duration> {
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER));
    }
    let target = parse_http_date(value)?;
    let now = now_ms / 1000;
    let delay = target.saturating_sub(now);
    Some(Duration::from_secs(delay).min(MAX_RETRY_AFTER))
}

fn parse_http_date(value: &str) -> Option<u64> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() != 6 || parts[5] != "GMT" {
        return None;
    }
    let day = parts[1].parse::<u64>().ok()?;
    let month = match parts[2] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year = parts[3].parse::<u64>().ok()?;
    let mut clock = parts[4].split(':');
    let hour = clock.next()?.parse::<u64>().ok()?;
    let minute = clock.next()?.parse::<u64>().ok()?;
    let second = clock.next()?.parse::<u64>().ok()?;
    if clock.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

fn days_from_civil(year: u64, month: u64, day: u64) -> Option<u64> {
    if year < 1970 || month == 0 || month > 12 || day == 0 || day > 31 {
        return None;
    }
    let last = year - 1;
    let leap_days = last / 4 - 492 - (last / 100 - 19) + (last / 400 - 4);
    let mut days = (year - 1970) * 365 + leap_days;
    let mut month_days = [31u64, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) {
        month_days[1] = 29;
    }
    for days_in_month in month_days.iter().take((month - 1) as usize) {
        days += *days_in_month;
    }
    days += day - 1;
    Some(days)
}

/// The sanitized status of one route, used for error classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    AuthTicket,
    GameJoin,
    Assertion,
    JoinScript,
}

impl Route {
    fn supports_csrf(self) -> bool {
        matches!(self, Self::AuthTicket | Self::GameJoin)
    }
}

struct RequestSpec {
    method: Method,
    url: TicketUrl,
    body: Vec<u8>,
    max_body_bytes: usize,
    route: Route,
}

impl Drop for RequestSpec {
    fn drop(&mut self) {
        scrub(&mut self.body);
        // `TicketUrl` has its own drop glue.
    }
}

#[derive(Default)]
struct CsrfCache {
    credential: Option<[u8; 32]>,
    entries: Vec<(String, Vec<u8>)>,
}

impl CsrfCache {
    fn scope(&mut self, credential: [u8; 32]) {
        if self.credential != Some(credential) {
            self.clear();
            self.credential = Some(credential);
        }
    }

    fn get(&self, host: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(entry_host, _)| entry_host == host)
            .map(|(_, token)| token.as_slice())
    }

    fn store(&mut self, host: &str, token: Vec<u8>) -> Result<(), TicketError> {
        if token.is_empty()
            || token.len() > CSRF_TOKEN_MAX_BYTES
            || token.iter().any(|byte| matches!(*byte, 0 | b'\r' | b'\n'))
        {
            return Err(TicketError::MalformedResponse);
        }
        if let Some((_, existing)) = self
            .entries
            .iter_mut()
            .find(|(entry_host, _)| entry_host == host)
        {
            scrub(existing);
            *existing = token;
            return Ok(());
        }
        self.entries.push((host.to_owned(), token));
        Ok(())
    }

    fn clear(&mut self) {
        for (_, token) in &mut self.entries {
            scrub(token);
        }
        self.entries.clear();
    }
}

impl Drop for CsrfCache {
    fn drop(&mut self) {
        self.clear();
    }
}

// ---------------------------------------------------------------------------
// Credential loading
// ---------------------------------------------------------------------------

/// Loads the caller's credential from a file or [`CREDENTIAL_ENV`].
///
/// The file wins when both are present. A file that was named but cannot be
/// read or parsed is an error; the loader never falls back to the
/// environment silently.
pub fn load_credential(file: Option<&Path>) -> Result<SessionCredential, CredentialError> {
    load_credential_with(file, |name| std::env::var_os(name))
}

/// Loads the credential with an injected environment lookup.
///
/// Tests use this to prove precedence and fallback without mutating the
/// process environment.
pub fn load_credential_with(
    file: Option<&Path>,
    environment: impl FnOnce(&str) -> Option<OsString>,
) -> Result<SessionCredential, CredentialError> {
    if let Some(path) = file {
        let mut bytes = read_credential_file(path)?;
        let result = parse_credential_bytes(&bytes);
        zeroize_bytes(&mut bytes);
        return result;
    }
    let Some(value) = environment(CREDENTIAL_ENV) else {
        return Err(CredentialError::NoSource);
    };
    let mut bytes = value.into_string().map_err(|_| CredentialError::Invalid {
        reason: "the environment credential is not valid UTF-8",
    })?;
    let result = parse_credential_bytes(bytes.as_bytes());
    bytes.zeroize();
    result
}

/// Loads a caller-supplied 32-byte P-256 scalar for `EncryptedServerFields`.
///
/// The file holds either standard base64 or 64 hex digits. Only the decoded
/// scalar is kept; the file buffer is zeroized before returning and the
/// scalar is zeroized on drop. This is the interop seam for a session whose
/// key material came from outside the join response; the player never derives
/// the scalar from the ticket and never writes it to disk.
pub fn load_join_ticket_key(path: &Path) -> Result<Zeroizing<[u8; 32]>, JoinTicketKeyError> {
    const LIMIT: usize = 4096;
    let file = File::open(path).map_err(|error| JoinTicketKeyError::File {
        path: path.to_path_buf(),
        kind: error.kind(),
    })?;
    let mut bytes = Vec::new();
    if let Err(error) = file.take(LIMIT as u64 + 1).read_to_end(&mut bytes) {
        zeroize_bytes(&mut bytes);
        return Err(JoinTicketKeyError::File {
            path: path.to_path_buf(),
            kind: error.kind(),
        });
    }
    if bytes.len() > LIMIT {
        zeroize_bytes(&mut bytes);
        return Err(JoinTicketKeyError::FileTooLarge {
            path: path.to_path_buf(),
            limit: LIMIT,
        });
    }
    let mut start = 0;
    let mut end = bytes.len();
    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let text = &bytes[start..end];
    let decoded = if text.len() == 64 && text.iter().all(u8::is_ascii_hexdigit) {
        decode_hex(text)
    } else {
        std::str::from_utf8(text).ok().and_then(decode_base64)
    };
    zeroize_bytes(&mut bytes);
    let decoded = Zeroizing::new(decoded.ok_or(JoinTicketKeyError::Invalid)?);
    if decoded.len() != 32 {
        return Err(JoinTicketKeyError::Invalid);
    }
    let mut scalar = Zeroizing::new([0u8; 32]);
    scalar.copy_from_slice(&decoded);
    Ok(scalar)
}

/// Decodes an even-length hex string.
fn decode_hex(text: &[u8]) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let nibble = |byte: u8| -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    };
    text.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Some(nibble(pair[0])? << 4 | nibble(pair[1])?))
        .collect()
}

fn read_credential_file(path: &Path) -> Result<Vec<u8>, CredentialError> {
    let file = File::open(path).map_err(|error| CredentialError::File {
        path: path.to_path_buf(),
        kind: error.kind(),
    })?;
    let mut bytes = Vec::new();
    if let Err(error) = file
        .take(CREDENTIAL_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
    {
        zeroize_bytes(&mut bytes);
        return Err(CredentialError::File {
            path: path.to_path_buf(),
            kind: error.kind(),
        });
    }
    if bytes.len() > CREDENTIAL_MAX_BYTES {
        zeroize_bytes(&mut bytes);
        return Err(CredentialError::FileTooLarge {
            path: path.to_path_buf(),
            limit: CREDENTIAL_MAX_BYTES,
        });
    }
    Ok(bytes)
}

fn parse_credential_bytes(raw: &[u8]) -> Result<SessionCredential, CredentialError> {
    let raw = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(raw);
    let mut value = trim_ascii_whitespace(raw);
    if starts_with_ignore_ascii_case(value, b"cookie:") {
        value = trim_ascii_whitespace(&value[b"cookie:".len()..]);
    }
    if let Some(index) = value.iter().position(|byte| *byte == b'=') {
        let (name, rest) = value.split_at(index);
        let name = trim_ascii_whitespace(name);
        if name.eq_ignore_ascii_case(b".ROBLOSECURITY")
            || name.eq_ignore_ascii_case(b"ROBLOSECURITY")
        {
            value = trim_ascii_whitespace(&rest[1..]);
        }
    }
    if value.is_empty() {
        return Err(CredentialError::Invalid {
            reason: "the credential is empty",
        });
    }
    if value.contains(&b';') {
        return Err(CredentialError::Invalid {
            reason: "more than one cookie was supplied",
        });
    }
    SessionCredential::new(value.to_vec()).map_err(|error| CredentialError::Invalid {
        reason: match error {
            TicketError::NoCredential => "the credential is empty",
            _ => "the credential contains invalid bytes",
        },
    })
}

fn starts_with_ignore_ascii_case(value: &[u8], prefix: &[u8]) -> bool {
    value.len() >= prefix.len() && value[..prefix.len()].eq_ignore_ascii_case(prefix)
}

// ---------------------------------------------------------------------------
// Diagnostic report
// ---------------------------------------------------------------------------

/// Writes the `auth-ticket` diagnostic report.
///
/// Only the ticket length, the local expiry and the join metadata are printed.
/// The ticket bytes, cookie, CSRF token, assertion, session-id value and URL
/// are never printed. Optional fields print `<none>`; session material prints
/// `<redacted>`.
pub fn write_ticket_report(ticket: &PlaceTicket, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "ticket_length: {}", ticket.len())?;
    writeln!(out, "expires_at_ms: {}", ticket.expires_at_ms())?;
    let join = ticket.join();
    writeln!(out, "place_id: {}", join.place_id)?;
    write_optional_text(out, "job_id", join.job_id.as_deref())?;
    write_optional_number(out, "user_id", join.user_id)?;
    write_optional_text(out, "user_name", join.user_name.as_deref())?;
    write_optional_text(out, "display_name", join.display_name.as_deref())?;
    write_optional_text(out, "membership_type", join.membership_type.as_deref())?;
    write_optional_number(out, "account_age", join.account_age)?;
    write_optional_number(out, "character_appearance_id", join.character_appearance_id)?;
    write_optional_number(out, "universe_id", join.universe_id)?;
    writeln!(
        out,
        "session_id: {}",
        if join.session_id().is_some() {
            "<redacted>"
        } else {
            "<none>"
        }
    )?;
    writeln!(
        out,
        "random_seed1: {}",
        if join.random_seed1().is_some() {
            "<redacted>"
        } else {
            "<none>"
        }
    )?;
    write_optional_text(out, "machine_address", join.machine_address.as_deref())?;
    write_optional_number(out, "server_port", join.server_port)?;
    write_optional_number(
        out,
        "server_connections",
        Some(join.server_connections.len()),
    )?;
    write_optional_number(out, "udmux_endpoints", Some(join.udmux_endpoints.len()))?;
    write_optional_number(out, "queue_position", join.queue_position)?;
    Ok(())
}

fn write_optional_text(out: &mut impl Write, name: &str, value: Option<&str>) -> io::Result<()> {
    match value {
        Some(value) => writeln!(out, "{name}: {}", safe_text(value)),
        None => writeln!(out, "{name}: <none>"),
    }
}

fn write_optional_number(
    out: &mut impl Write,
    name: &str,
    value: Option<impl fmt::Display>,
) -> io::Result<()> {
    match value {
        Some(value) => writeln!(out, "{name}: {value}"),
        None => writeln!(out, "{name}: <none>"),
    }
}

fn safe_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len().min(256));
    for character in value.chars().take(256) {
        if character.is_control() {
            out.push('?');
        } else {
            out.push(character);
        }
    }
    if value.chars().count() > 256 {
        out.push_str("...");
    }
    out
}

// ---------------------------------------------------------------------------
// Live join wiring
// ---------------------------------------------------------------------------

/// A completed handshake-only live join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveJoinReport {
    /// The requested place id.
    pub place_id: i64,
    /// The claimed player id sent in `0x8A`.
    pub player_id: i64,
    /// The server-assigned RakNet peer id.
    pub peer_id: u32,
    /// The negotiated MTU.
    pub mtu: Option<u16>,
}

/// A failure of the handshake-only live join.
#[derive(Debug)]
pub enum LiveJoinError {
    /// Place-ticket acquisition failed.
    Ticket(TicketError),
    /// A required join-response field was absent.
    MissingMetadata(&'static str),
    /// The join response has no usable game-server address.
    ServerAddress,
    /// The local UDP socket could not be bound.
    Bind(io::ErrorKind),
    /// The session layer failed the handshake.
    Session(rbx_net::roblox::Error),
    /// The server rejected the join.
    Rejected(JoinRejection),
    /// The connection closed during the handshake.
    Disconnected(DisconnectReason),
    /// The server sent a `0x9B` challenge, which this spec does not answer.
    ChallengeUnsupported,
    /// The handshake did not complete in time.
    Timeout,
}

impl fmt::Display for LiveJoinError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ticket(error) => write!(formatter, "{error}"),
            Self::MissingMetadata(field) => {
                write!(formatter, "the join response is missing {field}")
            }
            Self::ServerAddress => {
                formatter.write_str("the join response has no usable game-server address")
            }
            Self::Bind(kind) => write!(formatter, "could not bind a local UDP socket ({kind:?})"),
            Self::Session(_) => formatter.write_str("the join handshake failed"),
            Self::Rejected(rejection) => {
                write!(formatter, "the server rejected the join ({rejection:?})")
            }
            Self::Disconnected(reason) => {
                write!(
                    formatter,
                    "the connection closed during the join ({reason:?})"
                )
            }
            Self::ChallengeUnsupported => formatter
                .write_str("the server sent a 0x9B challenge, which rustblox does not answer"),
            Self::Timeout => formatter.write_str("the join handshake timed out"),
        }
    }
}

impl std::error::Error for LiveJoinError {}

/// The `rbx-net` session configuration for one live join.
///
/// [`LiveJoinConfig::into_client_config`] hands the configuration to the
/// session. Both this wrapper's and `rbx-net`'s `Debug` print the ticket,
/// security key and session id as redacted markers; the accessors expose only
/// lengths and comparisons until the caller consumes the value.
pub struct LiveJoinConfig {
    config: ClientConfig,
}

impl Drop for LiveJoinConfig {
    fn drop(&mut self) {
        self.config.zeroize_secrets();
    }
}

impl LiveJoinConfig {
    /// The claimed player id sent in `0x8A`.
    pub fn player_id(&self) -> i64 {
        self.config.player_id
    }

    /// The configured ticket length.
    pub fn ticket_len(&self) -> usize {
        self.config.ticket.len()
    }

    /// Compares the configured ticket with `bytes` without copying either.
    pub fn ticket_is(&self, bytes: &[u8]) -> bool {
        self.config.ticket == bytes
    }

    /// The `0x90` client-information JSON.
    pub fn client_info_json(&self) -> &[u8] {
        &self.config.client_info.json
    }

    /// The configured session-id length.
    pub fn session_id_len(&self) -> usize {
        self.config.session_id.len()
    }

    /// Consumes the wrapper and returns the join-ready session configuration.
    ///
    /// The returned [`ClientConfig`] keeps the wrapper's redaction contract:
    /// its own `Debug` prints the ticket, security key and session id as
    /// redacted markers. The caller must move the value into
    /// [`rbx_net::roblox::ClientSession`], which wipes those secrets when it
    /// drops.
    pub fn into_client_config(mut self) -> ClientConfig {
        // Take the config out so its secrets move to the session, which wipes
        // them when it drops; this wrapper's own drop then sees a default.
        std::mem::take(&mut self.config)
    }
}

impl fmt::Debug for LiveJoinConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveJoinConfig")
            .field("player_id", &self.config.player_id)
            .field("ticket_len", &self.config.ticket.len())
            .field("ticket", &"<redacted>")
            .finish()
    }
}

/// Builds the redacted live-join configuration from a place ticket.
///
/// This copies the opaque ticket once into the session configuration, which is
/// the `rbx-net` contract. The source ticket remains zeroizing. The JSON
/// document contains only the non-secret join metadata.
pub fn live_join_config(ticket: &PlaceTicket) -> Result<LiveJoinConfig, LiveJoinError> {
    client_config_from_ticket(ticket).map(|config| LiveJoinConfig { config })
}

fn client_config_from_ticket(ticket: &PlaceTicket) -> Result<ClientConfig, LiveJoinError> {
    let join = ticket.join();
    let player_id = join
        .user_id
        .filter(|user_id| *user_id > 0)
        .ok_or(LiveJoinError::MissingMetadata("UserId"))?;
    if ticket.len() > JoinLimits::DEFAULT.max_ticket_bytes {
        return Err(LiveJoinError::Ticket(TicketError::TicketTooLarge {
            len: ticket.len(),
        }));
    }
    let (_, _, build) = join_identity();
    let join_data = match build {
        ClientBuild::Android => join.android_join_data_json(),
        ClientBuild::Desktop => join.join_data_json(),
    };
    if join_data.len() > JoinLimits::DEFAULT.max_client_info_bytes {
        return Err(LiveJoinError::MissingMetadata("join data size"));
    }
    let client_info = match build.client_info_v1(36) {
        Some(envelope) => ClientInfo::v1(join_data, envelope),
        None => ClientInfo::new(join_data),
    };
    let session_id = match matrix_var("SESSIONID").as_deref() {
        Some("empty") => Vec::new(),
        Some("short") => b"00000000-0000-0000-0000-000000000000".to_vec(),
        _ => join.session_id().unwrap_or_default().to_vec(),
    };
    if session_id.len() > JoinLimits::DEFAULT.max_session_id_bytes
        || session_id
            .iter()
            .any(|byte| matches!(*byte, 0 | b'\r' | b'\n'))
    {
        return Err(LiveJoinError::MissingMetadata("SessionId"));
    }
    let (platform, product_name, build) = join_identity();
    // The `0x8A` self-check pair is derived from the ticket
    // (`mix32(XXH32(ticket, 1))` and that word plus `0xF4520FF3`). HASH=raw
    // writes the unmixed XXH32 word instead, and HASH=seed fills the
    // `crypto_hash` string with the recovered 32-byte mixer seed, so a live
    // probe can tell which shape the server validates.
    let raw_words = || {
        let hash = u64::from(rbx_net::roblox::build_security::xxh32(ticket.as_bytes(), 1));
        (hash, hash.wrapping_add(0xF452_0FF3))
    };
    let seed = || rbx_net::roblox::build_security::crypto_hash_seed(ticket.as_bytes()).to_vec();
    let (ticket_hash_words, crypto_hash) = match matrix_var("HASH").as_deref() {
        Some("raw") => (Some(raw_words()), None),
        Some("seed") => (None, Some(seed())),
        Some("seedraw") => (Some(raw_words()), Some(seed())),
        _ => (None, None),
    };
    let place_nonce = match matrix_var("NONCE").as_deref() {
        Some("0" | "none") => None,
        // A 6-byte varint probes whether the edge validates the nonce value
        // or only its framing.
        Some("6") => Some(PlaceNonce { value: 1_i64 << 40 }),
        // A deterministic diagnostic value; the official writer never sends
        // the place id (`0x1057c772e` uses a fresh random word).
        Some("place") => Some(PlaceNonce {
            value: join.place_id,
        }),
        _ => Some(
            PlaceNonce::fresh(build).ok_or(LiveJoinError::MissingMetadata("0x92 nonce entropy"))?,
        ),
    };
    let mut config = ClientConfig {
        ticket: ticket.as_bytes().to_vec(),
        player_id,
        protocol_version: 36,
        build,
        security_key: build.security_key().to_vec(),
        platform: platform.as_bytes().to_vec(),
        product_name: product_name.as_bytes().to_vec(),
        session_id,
        client_info,
        ticket_hash_words,
        crypto_hash,
        place_nonce,
        spawn_before_ticket: matrix_var("ORDER").as_deref() == Some("spawn-first"),
        ..ClientConfig::default()
    };
    // The Android client's join is `0xA8`, `0x90`, `0x92`, `0x8A` and an
    // empty `0x8F` (`docs/spec/rtcio-app.md` §8.14).
    config.spawn_name = Some(Vec::new());
    if matrix_var("NO_9298").is_some() {
        config.spawn_name = None;
        config.place_nonce = None;
    }
    if build == ClientBuild::Android {
        config
            .preamble
            .extend(rbx_net::roblox::encode_ticket_proof(&config.ticket));
        // Probe: a complete message (hex) to send before `0x90`.
        if let Some(hex) = matrix_var("PREAMBLE")
            && let Some(bytes) = decode_hex(hex.trim().as_bytes())
        {
            config.preamble.push(bytes);
        }
    }
    config.early_data = None;
    config.challenge_answer = None;
    eprintln!(
        "rtcio-matrix join platform={} product={} session_id_len={} nonce={:?} spawn_first={} \
         doc_len={} client_version={:?} rcc_version={:?}",
        String::from_utf8_lossy(&config.platform),
        String::from_utf8_lossy(&config.product_name),
        config.session_id.len(),
        config.place_nonce.map(|nonce| nonce.value),
        config.spawn_before_ticket,
        config.client_info.document_len(),
        matrix_var("CLIENT_VERSION"),
        join.rcc_version.as_deref()
    );
    Ok(config)
}

/// Obtains a place ticket and performs the join handshake against the
/// advertised game server. It stops once the RakNet/application handshake
/// completes; building the world from the server's join data is a separate
/// task.
pub fn live_join<H: TicketHttp, C: TicketClock>(
    provider: &mut LiveTicketProvider<H, C>,
    credential: &SessionCredential,
    target: &PlaceTarget,
) -> Result<LiveJoinReport, LiveJoinError> {
    let ticket = provider
        .place_ticket(credential, target)
        .map_err(LiveJoinError::Ticket)?;
    connect_live(&ticket)
}

/// Performs the handshake for an already acquired ticket.
pub fn connect_live(ticket: &PlaceTicket) -> Result<LiveJoinReport, LiveJoinError> {
    let join = ticket.join();
    let place_id = join.place_id;
    let player_id = join
        .user_id
        .filter(|user_id| *user_id > 0)
        .ok_or(LiveJoinError::MissingMetadata("UserId"))?;
    let config = live_join_config(ticket)?.into_client_config();
    let server = server_address(join)?;
    let bind = match server {
        Address::V4 { .. } => "0.0.0.0:0",
        Address::V6 { .. } => "[::]:0",
    };
    let transport = UdpTransport::bind(bind).map_err(|error| match error {
        rbx_net::roblox::TransportError::Io { kind, .. } => LiveJoinError::Bind(kind),
        _ => LiveJoinError::Bind(io::ErrorKind::Other),
    })?;
    let client_guid = client_guid();
    let mut session = ClientSession::new(Box::new(transport), server, client_guid, config);
    let start = Instant::now();
    loop {
        let now_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let events = session.poll(now_ms).map_err(LiveJoinError::Session)?;
        for event in events {
            match event {
                ClientEvent::Joined(info) => {
                    return Ok(report(place_id, player_id, info, session.mtu()));
                }
                ClientEvent::Rejected { rejection, .. } => {
                    return Err(LiveJoinError::Rejected(rejection));
                }
                ClientEvent::Disconnected(reason) => {
                    return Err(LiveJoinError::Disconnected(reason));
                }
                ClientEvent::Challenge(_) => {
                    return Err(LiveJoinError::ChallengeUnsupported);
                }
                _ => {}
            }
        }
        if now_ms > 45_000 {
            return Err(LiveJoinError::Timeout);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn report(place_id: i64, player_id: i64, info: ClientJoinInfo, mtu: Option<u16>) -> LiveJoinReport {
    LiveJoinReport {
        place_id,
        player_id,
        peer_id: info.peer_id,
        mtu,
    }
}

fn server_address(join: &PlaceJoin) -> Result<Address, LiveJoinError> {
    let (host, port) = if let Some(address) = join.machine_address.as_deref() {
        (address, join.server_port)
    } else if let Some(connection) = join.server_connections.first() {
        (connection.address.as_str(), Some(connection.port))
    } else if let Some(connection) = join.udmux_endpoints.first() {
        (connection.address.as_str(), Some(connection.port))
    } else {
        return Err(LiveJoinError::MissingMetadata("MachineAddress"));
    };
    let port = port.ok_or(LiveJoinError::MissingMetadata("ServerPort"))?;
    let mut resolved = (host, port)
        .to_socket_addrs()
        .map_err(|_| LiveJoinError::ServerAddress)?;
    let address = resolved.next().ok_or(LiveJoinError::ServerAddress)?;
    Ok(match address {
        SocketAddr::V4(address) => Address::V4 {
            address: address.ip().octets(),
            port: address.port(),
        },
        SocketAddr::V6(address) => Address::V6 {
            family: 23,
            port: address.port(),
            flow_info: address.flowinfo(),
            address: address.ip().octets(),
            scope_id: address.scope_id(),
        },
    })
}

fn client_guid() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(1);
    nanos ^ (u64::from(std::process::id()) << 32) ^ 0xA5A5_5A5A_1234_5678
}

// ---------------------------------------------------------------------------
// Test doubles
// ---------------------------------------------------------------------------

/// A scripted [`TicketProvider`] that performs no I/O.
///
/// It records every target and returns the next scripted result. An empty
/// script yields [`TicketError::NoCredential`].
#[derive(Debug)]
pub struct FakeTicketProvider {
    script: VecDeque<Result<PlaceTicket, TicketError>>,
    targets: Vec<PlaceTarget>,
}

impl FakeTicketProvider {
    /// Builds a provider with a scripted sequence.
    pub fn new(script: Vec<Result<PlaceTicket, TicketError>>) -> Self {
        Self {
            script: script.into(),
            targets: Vec::new(),
        }
    }

    /// The targets observed so far, in call order.
    pub fn targets(&self) -> &[PlaceTarget] {
        &self.targets
    }
}

impl TicketProvider for FakeTicketProvider {
    fn place_ticket(
        &mut self,
        credential: &SessionCredential,
        target: &PlaceTarget,
    ) -> Result<PlaceTicket, TicketError> {
        self.targets.push(target.clone());
        if credential.is_empty() {
            return Err(TicketError::NoCredential);
        }
        self.script
            .pop_front()
            .unwrap_or(Err(TicketError::NoCredential))
    }
}

/// One sanitized record of a request received by [`FakeTicketHttp`].
///
/// The record keeps the method, host, path, header names/values and body for
/// assertions; `Debug` prints names only and the values are zeroized on drop.
pub struct RecordedRequest {
    /// The request method.
    pub method: Method,
    /// The requested host.
    pub host: String,
    /// The path without a query.
    pub path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RecordedRequest {
    /// Returns a request header's value.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether the request carried the named header.
    pub fn has_header(&self, name: &str) -> bool {
        self.header(name).is_some()
    }

    /// The request body.
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// The header names, lowercased.
    pub fn header_names(&self) -> Vec<&str> {
        self.headers.iter().map(|(name, _)| name.as_str()).collect()
    }
}

impl fmt::Debug for RecordedRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecordedRequest")
            .field("method", &self.method)
            .field("host", &self.host)
            .field("path", &self.path)
            .field("headers", &self.header_names())
            .field("body_len", &self.body.len())
            .finish()
    }
}

impl Drop for RecordedRequest {
    fn drop(&mut self) {
        for (_, value) in &mut self.headers {
            value.zeroize();
        }
        scrub(&mut self.body);
    }
}

/// A canned response for [`FakeTicketHttp`].
pub struct FakeResponse {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl FakeResponse {
    /// Builds a response with no headers or body.
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: Vec::new(),
        }
    }

    /// Adds or replaces one header.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name, value);
        self
    }

    /// Replaces the body.
    pub fn with_body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    fn into_response(mut self) -> TicketHttpResponse {
        let status = self.status;
        let headers = std::mem::take(&mut self.headers);
        let body = std::mem::take(&mut self.body);
        TicketHttpResponse {
            status,
            headers,
            body,
        }
    }
}

impl fmt::Debug for FakeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FakeResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

impl Drop for FakeResponse {
    fn drop(&mut self) {
        scrub(&mut self.body);
    }
}

/// A scripted [`TicketHttp`] that performs no I/O.
pub struct FakeTicketHttp {
    script: VecDeque<FakeResponse>,
    requests: Vec<RecordedRequest>,
}

impl FakeTicketHttp {
    /// Builds a fake exchange with a scripted response sequence.
    pub fn new(script: Vec<FakeResponse>) -> Self {
        Self {
            script: script.into(),
            requests: Vec::new(),
        }
    }

    /// The requests received so far, in call order.
    pub fn requests(&self) -> &[RecordedRequest] {
        &self.requests
    }

    /// Appends a response to the script.
    pub fn push(&mut self, response: FakeResponse) {
        self.script.push_back(response);
    }
}

impl fmt::Debug for FakeTicketHttp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FakeTicketHttp")
            .field("scripted", &self.script.len())
            .field("requests", &self.requests.len())
            .finish()
    }
}

impl TicketHttp for FakeTicketHttp {
    fn execute(
        &mut self,
        request: TicketHttpRequest,
    ) -> Result<TicketHttpResponse, TransportError> {
        let host = request.url.host().to_owned();
        let path = request.url.path().to_owned();
        self.requests.push(RecordedRequest {
            method: request.method,
            host: host.clone(),
            path: path.clone(),
            headers: request
                .headers
                .iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
            body: request.body.clone(),
        });
        let Some(response) = self.script.pop_front() else {
            return Err(TransportError::new(
                TransportErrorKind::Protocol,
                Some(&host),
                Some(&path),
            ));
        };
        Ok(response.into_response())
    }
}

/// A fake clock with a recorded sleep schedule.
#[derive(Debug, Clone, Default)]
pub struct FakeClock {
    now_ms: u64,
    sleeps: Vec<u64>,
}

impl FakeClock {
    /// Builds a clock at `now_ms`.
    pub fn new(now_ms: u64) -> Self {
        Self {
            now_ms,
            sleeps: Vec::new(),
        }
    }

    /// Advances the clock.
    pub fn advance(&mut self, millis: u64) {
        self.now_ms = self.now_ms.saturating_add(millis);
    }

    /// The recorded sleep durations in milliseconds, in call order.
    pub fn sleeps(&self) -> &[u64] {
        &self.sleeps
    }

    /// The total recorded sleep.
    pub fn total_slept_ms(&self) -> u64 {
        self.sleeps.iter().copied().sum()
    }
}

impl TicketClock for FakeClock {
    fn now_millis(&self) -> u64 {
        self.now_ms
    }

    fn sleep(&mut self, duration: Duration) {
        let millis = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        self.sleeps.push(millis);
        self.now_ms = self.now_ms.saturating_add(millis);
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

/// A session credential restricted to authenticated Roblox-host fetches.
///
/// The cookie is held in memory only. Asset, avatar and thumbnail transports
/// attach it to `roblox.com` hosts and never to a CDN or a third-party host.
#[derive(Clone)]
pub struct FetchAuth {
    credential: Arc<SessionCredential>,
}

impl FetchAuth {
    /// Wraps a loaded session credential.
    pub fn new(credential: SessionCredential) -> Self {
        Self {
            credential: Arc::new(credential),
        }
    }

    /// The `Cookie` header value for a Roblox host.
    ///
    /// A credential is validated ASCII with no separators, so building the
    /// header cannot inject another header.
    pub fn cookie_header(&self) -> Option<String> {
        std::str::from_utf8(self.credential.expose())
            .ok()
            .map(|value| format!(".ROBLOSECURITY={value}"))
    }
}

impl fmt::Debug for FetchAuth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FetchAuth(<redacted>)")
    }
}

/// The `Cookie` header value for one request URL.
///
/// The cookie is returned only for a `roblox.com` host and only when the run
/// has an authenticated session; every other request is anonymous.
pub fn request_cookie(url: &str, auth: Option<&FetchAuth>) -> Option<String> {
    let auth = auth?;
    if !is_roblox_host(url) {
        return None;
    }
    auth.cookie_header()
}

/// Whether a URL points at `roblox.com` or one of its subdomains.
///
/// The credential is scoped to the registrable `roblox.com` domain: CDN hosts
/// (`rbxcdn.com`) and look-alike hosts never receive it.
pub fn is_roblox_host(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let Some(authority) = rest.split(['/', '?', '#']).next() else {
        return false;
    };
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_port.starts_with('[') {
        return false;
    }
    let host = host_port
        .split(':')
        .next()
        .unwrap_or(host_port)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    host == "roblox.com" || host.ends_with(".roblox.com")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn percent_encode(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(char::from(byte));
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }

    fn netstack_join_script() -> Value {
        let config = json!({
            "pubKey": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            "port": 59042,
            "caps": "AAAAAAAAAAAAAAAA",
            "certHashes": ["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
        })
        .to_string();
        json!({
            "ClientTicket": "1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17",
            "PlaceId": 123i64,
            "UserId": 1i64,
            "UdmuxEndpoints": [{"Address": "128.116.5.33", "Port": 52256}],
            "NetStackPort": 59042,
            "TokenValue": "AAAAAAAAAAAAAAAAAAAAAA==",
            "NetStackTokenValue": "EREREREREREREREREREREQ==",
            "MachineAddress": "10.206.17.140",
            "ServerPort": 52256,
            "NetStackConfig": percent_encode(&config)
        })
    }

    #[test]
    fn a_join_script_builds_the_rupp_transport_fields() {
        let script = netstack_join_script();
        let (_, join) =
            place_ticket_from_script(&script, None, &PlaceTarget::matchmaking(123), None, None)
                .expect("join script");
        let rtcio = join
            .rbx_transport()
            .expect("parsed")
            .expect("advertised transport");
        assert_eq!(rtcio.edge_address(), [128, 116, 5, 33]);
        assert_eq!(rtcio.edge_port(), 59042);
        assert_eq!(rtcio.machine_address(), [10, 206, 17, 140]);
        assert_eq!(rtcio.server_port(), 52256);
        assert_eq!(rtcio.token(), &[0; 16]);
        assert_eq!(rtcio.cert_hashes(), &[[0; 32]]);
        // The SNI uses NetStackTokenValue, the RUPP TLV uses TokenValue.
        assert_eq!(
            rtcio.sni_hostname(),
            "11111111111111111111111111111111-0ace118c-cc20.80740521.qdmux.roblox.com"
        );
        let debug = format!("{join:?}");
        assert!(!debug.contains("11111111"));
    }

    #[test]
    fn the_join_ticket_reaches_the_client_info_document() {
        let script = json!({
            "ClientTicket": "1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17",
            "PlaceId": 123i64,
            "UserId": 1i64,
            "RccVersion": "0.750.0.7502040",
            "PlaceVersion": 1838i64
        });
        let join_ticket = json!({
            "SerializedClientFields": "SYNTHETIC-CLIENT-FIELDS",
            "EncryptedServerFields": {
                "ephPubKey": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
                "nonce": "AAECAwQFBgcICQoLDA0ODw==",
                "ciphertext": "AAECAwQFBgcICQoLDA0ODw==",
                "tag": "AAECAwQFBgcICQoLDA0ODw=="
            }
        });
        let (_, join) = place_ticket_from_script(
            &script,
            Some(&join_ticket),
            &PlaceTarget::matchmaking(123),
            None,
            None,
        )
        .expect("join script");
        let document: Value =
            serde_json::from_slice(&join.join_data_json()).expect("join document");
        assert_eq!(
            document["__joinTicket"]["SerializedClientFields"],
            "SYNTHETIC-CLIENT-FIELDS"
        );
        assert_eq!(document["RccVersion"], "0.750.0.7502040");
        assert_eq!(document["PlaceVersion"], 1838);
        let debug = format!("{join:?}");
        assert!(!debug.contains("SYNTHETIC-CLIENT-FIELDS"));
        assert!(!debug.contains("__joinTicket"));
    }

    #[test]
    fn a_join_script_without_netstack_fields_is_not_rtcio() {
        let script = json!({
            "ClientTicket": "1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17",
            "PlaceId": 123i64,
            "UserId": 1i64,
            "MachineAddress": "10.206.17.140",
            "ServerPort": 52256
        });
        let (_, join) =
            place_ticket_from_script(&script, None, &PlaceTarget::matchmaking(123), None, None)
                .expect("join script");
        assert!(join.rbx_transport().expect("parsed").is_none());
    }

    #[test]
    fn credential_scrubs_its_buffer() {
        let mut credential = SessionCredential::new(vec![b'S'; 32]).expect("valid");
        assert_eq!(credential.len(), 32);
        credential.scrub_for_test();
        assert!(credential.bytes.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn tickets_scrub_their_buffers() {
        let mut ticket = PlaceTicket::from_static(b"FAKE;TICKET");
        ticket.scrub_for_test();
        assert!(ticket.bytes.iter().all(|byte| *byte == 0));
        let mut account = AccountTicket {
            bytes: b"FAKE;ACCOUNT".to_vec(),
        };
        account.scrub_for_test();
        assert!(account.bytes.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn freshness_expires_after_the_local_margin() {
        let ticket = PlaceTicket::from_test_parts(
            b"1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17".to_vec(),
            PlaceJoin::default(),
            1_000,
        );
        assert!(ticket.is_fresh(1_000));
        assert!(ticket.is_fresh(121_000));
        assert!(!ticket.is_fresh(121_001));
        assert_eq!(ticket.expires_at_ms(), 121_000);
    }

    #[test]
    fn url_sanitizer_redacts_secret_values() {
        let url = "https://assetgame.roblox.com/Game/Join.ashx?ticketVersion=2&ticket=FAKETICKET&sig=FAKESIG&placeId=1";
        let sanitized = sanitize_url(url);
        assert!(!sanitized.contains("FAKETICKET"));
        assert!(!sanitized.contains("FAKESIG"));
        assert!(sanitized.contains("placeId=1"));
        assert!(sanitized.contains("/Game/Join.ashx"));
    }

    #[test]
    fn retry_after_parses_seconds_and_http_dates() {
        assert_eq!(parse_retry_after("7", 0), Some(Duration::from_secs(7)));
        assert_eq!(
            parse_retry_after("Thu, 01 Jan 1970 00:00:07 GMT", 0),
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 0),
            Some(MAX_RETRY_AFTER)
        );
        assert_eq!(parse_retry_after("bogus", 0), None);
    }

    #[test]
    fn the_fetch_credential_is_scoped_to_roblox_hosts() {
        assert!(is_roblox_host(
            "https://assetdelivery.roblox.com/v1/asset?id=1"
        ));
        assert!(is_roblox_host("http://user@www.roblox.com:443/"));
        assert!(is_roblox_host("https://roblox.com."));
        assert!(!is_roblox_host("https://tr.rbxcdn.com/image.png"));
        assert!(!is_roblox_host("https://evilroblox.com/asset"));
        assert!(!is_roblox_host("https://roblox.com.evil.test/"));
        assert!(!is_roblox_host("file:///tmp/face.png"));
        let credential = SessionCredential::new(b"SECRET-COOKIE".to_vec()).expect("credential");
        let auth = FetchAuth::new(credential);
        assert_eq!(
            auth.cookie_header().as_deref(),
            Some(".ROBLOSECURITY=SECRET-COOKIE")
        );
        let debug = format!("{auth:?}");
        assert_eq!(debug, "FetchAuth(<redacted>)");
        assert!(!debug.contains("SECRET"));
    }

    #[test]
    fn request_cookies_stay_on_roblox_hosts() {
        let credential = SessionCredential::new(b"SECRET-COOKIE".to_vec()).expect("credential");
        let auth = FetchAuth::new(credential);
        assert_eq!(
            request_cookie(
                "https://avatar.roblox.com/v2/avatar/users/1/avatar",
                Some(&auth)
            )
            .as_deref(),
            Some(".ROBLOSECURITY=SECRET-COOKIE")
        );
        assert_eq!(
            request_cookie(
                "https://assetdelivery.roblox.com/v1/asset?id=1",
                Some(&auth)
            )
            .as_deref(),
            Some(".ROBLOSECURITY=SECRET-COOKIE")
        );
        assert_eq!(
            request_cookie("https://tr.rbxcdn.com/image.png", Some(&auth)),
            None
        );
        assert_eq!(
            request_cookie("https://example.com/asset", Some(&auth)),
            None
        );
        assert_eq!(request_cookie("https://roblox.com/x", None), None);
    }

    #[test]
    fn job_id_rejects_header_breakers() {
        assert!(JobId::new("00000000-0000-0000-0000-000000000001").is_ok());
        assert!(JobId::new("").is_err());
        assert!(JobId::new("bad id").is_err());
        assert!(JobId::new("line\nbreak").is_err());
    }

    /// The synthetic envelope from `docs/spec/join-ticket-encryption.md` §9.1.
    fn synthetic_join_ticket() -> Value {
        json!({
            "SerializedClientFields": "e30=",
            "EncryptedServerFields": {
                "ephPubKey": "Tv7YmbD26cOPu7BA21GTVYCVffCkgSVaKweIr8zuPnkaU5klUWNBoo9ALGXw8kt2c7m5cYvYuVAHqG5y9tUaoA==",
                "nonce": "AAECAwQFBgcICQoL",
                "ciphertext": "ja1Dm3FYIf6204aeGnocDqMrM6eiq5Tex4gLziktsUIlU1pbCuBZ3w5kdC3Ai5IQLHBMgGEsxVxnC9EGrqWhAojvu2Pmg2pgM0MTCjAoBD3ois80ow0QTQnQyy52ZnA5fq7DTqTJMx0oOlA=",
                "tag": "XrbQWxk7RogXjATOq6/+Qg=="
            }
        })
    }

    fn synthetic_scalar() -> [u8; 32] {
        [
            0x6a, 0x3f, 0x19, 0xf2, 0xc1, 0xd8, 0x4b, 0x7e, 0x5a, 0x09, 0xc3, 0xd2, 0xe1, 0xf4,
            0x0b, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 0xff, 0xee, 0xdd, 0xcc, 0xbb,
            0xaa, 0x99, 0x88, 0x77,
        ]
    }

    #[test]
    fn a_supplied_scalar_opens_and_merges_the_server_fields() {
        let mut join = PlaceJoin {
            place_id: 123,
            join_ticket: Some(Zeroizing::new(synthetic_join_ticket().to_string())),
            ..PlaceJoin::default()
        };
        join.decrypt_server_fields(&synthetic_scalar())
            .expect("the synthetic envelope opens");
        assert_eq!(join.session_id(), Some(b"synthetic-session".as_slice()));
        assert_eq!(join.user_id, Some(1234));
        assert_eq!(join.api_security_token(), Some("synthetic-token"));
        let document: Value =
            serde_json::from_slice(&join.join_data_json()).expect("join data JSON");
        assert_eq!(document["SessionId"], "synthetic-session");
        assert_eq!(document["UserId"], 1234);
        assert_eq!(document["APIsecurityToken"], "synthetic-token");
        assert_eq!(document["Timestamp"], 1_700_000_000);
        let debug = format!("{join:?}");
        assert!(!debug.contains("synthetic-session"));
    }

    #[test]
    fn a_wrong_scalar_does_not_merge_the_server_fields() {
        let mut join = PlaceJoin {
            place_id: 123,
            join_ticket: Some(Zeroizing::new(synthetic_join_ticket().to_string())),
            ..PlaceJoin::default()
        };
        let mut scalar = synthetic_scalar();
        scalar[0] ^= 1;
        assert_eq!(
            join.decrypt_server_fields(&scalar),
            Err(TicketError::JoinTicket(JoinTicketError::Authentication))
        );
        assert_eq!(join.session_id(), None);
        assert!(join.server_fields_json().is_none());
    }
}
