//! Conformance tests for `docs/spec/auth-ticket.md`.
//!
//! Every test below uses the fake HTTP exchange and the fake clock. The one
//! live test is ignored and requires `RUSTBLOX_ROBLOX_COOKIE`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use player::engine::auth::{
    self, DEFAULT_USER_AGENT, FakeClock, FakeResponse, FakeTicketHttp, FakeTicketProvider,
    ForbiddenReason, GAME_JOIN_USER_AGENT, JobId, LiveTicketProvider, Method, PlaceJoin,
    PlaceRefusal, PlaceTarget, PlaceTicket, SessionCredential, TicketClock, TicketError,
    TicketObserver, TicketProvider, TicketTrace, TransportError, TransportErrorKind,
    write_ticket_report,
};
use serde_json::json;

const FAKE_TICKET: &[u8] = b"1700000000;RkFLRQ==;VkVDVE9S;VElDS0VU;17";
const CANARY: &str = "CANARY-SECRET-VALUE-DO-NOT-PRINT";

fn credential(value: &str) -> SessionCredential {
    SessionCredential::new(value.as_bytes().to_vec()).expect("valid credential")
}

fn target(place_id: i64) -> PlaceTarget {
    PlaceTarget::matchmaking(place_id)
}

fn success_body(ticket: &[u8]) -> Vec<u8> {
    let ticket = std::str::from_utf8(ticket).expect("ascii ticket");
    json!({
        "jobId": "00000000-0000-0000-0000-000000000001",
        "status": 2,
        "joinScript": {
            "ClientTicket": ticket,
            "PlaceId": 123_456_789i64,
            "GameId": "00000000-0000-0000-0000-000000000001",
            "UniverseId": 987_654_321i64,
            "UserId": 1i64,
            "UserName": "TestUser",
            "DisplayName": "TestUser",
            "MembershipType": "None",
            "AccountAge": 0,
            "SessionId": "FAKE-SESSION-ID",
            "RandomSeed1": "FAKE-SEED",
            "EphemeralEarlyPubKey": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
            "PepperId": 4_294_967_296i64,
            "TokenGenAlgorithm": 1i64,
            "MachineAddress": "127.0.0.1",
            "ServerPort": 53640
        },
        "message": null,
        "queuePosition": 0
    })
    .to_string()
    .into_bytes()
}

fn json_response(status: u16, value: serde_json::Value) -> FakeResponse {
    FakeResponse::new(status)
        .with_header("Content-Type", "application/json")
        .with_body(value.to_string().into_bytes())
}

fn csrf_response(token: &str) -> FakeResponse {
    json_response(
        403,
        json!({ "errors": [{ "code": 0, "message": "Token Validation Failed" }] }),
    )
    .with_header("x-csrf-token", token)
}

fn error_body(code: i64) -> serde_json::Value {
    json!({ "errors": [{ "code": code, "message": "FAKE service message" }] })
}

fn make_provider(
    script: Vec<FakeResponse>,
    clock: FakeClock,
) -> LiveTicketProvider<FakeTicketHttp, FakeClock> {
    LiveTicketProvider::new(FakeTicketHttp::new(script), clock)
}

#[derive(Default)]
struct TraceLog {
    lines: Vec<String>,
}

#[derive(Clone, Default)]
struct SharedTrace(std::rc::Rc<std::cell::RefCell<TraceLog>>);

impl TicketObserver for SharedTrace {
    fn observe(&mut self, trace: &TicketTrace) {
        self.0.borrow_mut().lines.push(format!("{trace:?}"));
    }
}

#[test]
fn csrf_challenge_then_success() {
    let mut provider = make_provider(
        vec![
            csrf_response("FAKE-CSRF-TOKEN"),
            json_response(
                200,
                serde_json::from_slice(&success_body(FAKE_TICKET)).expect("json"),
            ),
        ],
        FakeClock::new(1_000),
    );
    let credential = credential("FAKE-COOKIE");
    let ticket = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("ticket");
    assert_eq!(ticket.as_bytes(), FAKE_TICKET);
    assert_eq!(ticket.join().user_id, Some(1));
    assert_eq!(
        ticket.join().session_id(),
        Some(b"FAKE-SESSION-ID".as_slice())
    );
    assert_eq!(ticket.join().pepper_id(), Some(4_294_967_296));
    assert_eq!(ticket.join().token_gen_algorithm(), Some(1));
    assert_eq!(
        ticket.join().server_early_public_key(),
        Some(std::array::from_fn(|index| index as u8))
    );
    let requests = provider.http().requests();
    assert_eq!(requests.len(), 2);
    assert!(!requests[0].has_header("X-CSRF-TOKEN"));
    assert_eq!(requests[1].header("X-CSRF-TOKEN"), Some("FAKE-CSRF-TOKEN"));
    assert_eq!(requests[0].method, Method::Post);
    assert_eq!(requests[0].host, "gamejoin.roblox.com");
    assert_eq!(requests[0].path, "/v1/join-game");
}

#[test]
fn unauthenticated_stops_without_a_csrf_probe() {
    let mut provider = make_provider(vec![json_response(401, error_body(0))], FakeClock::new(0));
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("unauthenticated");
    assert_eq!(error, TicketError::Unauthenticated { code: Some(0) });
    assert_eq!(provider.http().requests().len(), 1);
}

#[test]
fn a_second_csrf_challenge_is_terminal() {
    let mut provider = make_provider(
        vec![csrf_response("FAKE-ONE"), csrf_response("FAKE-TWO")],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("rejected");
    assert_eq!(error, TicketError::CsrfRejected);
    assert_eq!(provider.http().requests().len(), 2);
}

#[test]
fn rate_limit_uses_the_injected_clock() {
    let mut provider = make_provider(
        vec![
            json_response(429, error_body(3)).with_header("Retry-After", "7"),
            json_response(
                200,
                serde_json::from_slice(&success_body(FAKE_TICKET)).expect("json"),
            ),
        ],
        FakeClock::new(10_000),
    );
    let credential = credential("FAKE-COOKIE");
    let ticket = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("ticket");
    assert_eq!(ticket.as_bytes(), FAKE_TICKET);
    assert_eq!(provider.clock().sleeps(), &[7_000]);
    assert_eq!(provider.clock().now_millis(), 17_000);
}

#[test]
fn rate_limit_is_bounded() {
    let mut provider = make_provider(
        vec![
            json_response(429, error_body(3)).with_header("Retry-After", "1"),
            json_response(429, error_body(3)).with_header("Retry-After", "2"),
            json_response(429, error_body(3)).with_header("Retry-After", "4"),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("rate limited");
    assert_eq!(
        error,
        TicketError::RateLimited {
            retry_after: Some(std::time::Duration::from_secs(4))
        }
    );
    assert_eq!(provider.http().requests().len(), 3);
    assert_eq!(provider.clock().sleeps(), &[1_000, 2_000]);
}

#[test]
fn bad_request_is_terminal() {
    let mut provider = make_provider(vec![json_response(400, error_body(-1))], FakeClock::new(0));
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("rejected");
    assert_eq!(error, TicketError::RequestRejected { code: Some(-1) });
    assert_eq!(provider.http().requests().len(), 1);
}

#[test]
fn place_refusal_keeps_the_service_message_out_of_the_error() {
    let mut provider = make_provider(
        vec![json_response(
            200,
            json!({
                "jobId": "JoinPlace=123456789;",
                "status": 0,
                "joinScriptUrl": null,
                "authenticationUrl": null,
                "authenticationTicket": null,
                "message": CANARY
            }),
        )],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect_err("refused");
    assert!(matches!(
        error,
        TicketError::PlaceRefused {
            status: 0,
            reason: PlaceRefusal::Unknown
        }
    ));
    assert!(!format!("{error} {error:?}").contains(CANARY));
    assert_eq!(provider.http().requests().len(), 1);
}

#[test]
fn creator_ban_is_classified() {
    let mut provider = make_provider(
        vec![json_response(
            200,
            json!({
                "status": 0,
                "statusData": { "creatorExperienceBan": { "Reason": CANARY } },
                "message": CANARY
            }),
        )],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("refused");
    assert!(matches!(
        error,
        TicketError::PlaceRefused {
            status: 0,
            reason: PlaceRefusal::Banned
        }
    ));
    assert!(!format!("{error} {error:?}").contains(CANARY));
}

#[test]
fn missing_ticket_is_malformed() {
    let mut provider = make_provider(
        vec![json_response(
            200,
            json!({
                "status": 2,
                "joinScript": { "PlaceId": 123_456_789i64 }
            }),
        )],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect_err("malformed");
    assert_eq!(error, TicketError::MalformedResponse);
}

#[test]
fn oversize_ticket_is_rejected_before_carriage() {
    let oversize = "A".repeat(auth::PLACE_TICKET_MAX_BYTES + 1);
    let mut provider = make_provider(
        vec![json_response(
            200,
            json!({
                "status": 2,
                "joinScript": {
                    "ClientTicket": oversize,
                    "PlaceId": 123_456_789i64
                }
            }),
        )],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect_err("too large");
    assert_eq!(
        error,
        TicketError::TicketTooLarge {
            len: auth::PLACE_TICKET_MAX_BYTES + 1
        }
    );
}

#[test]
fn credentials_are_never_printed() {
    let credential = credential(CANARY);
    let debug = format!("{credential:?}");
    assert!(!debug.contains(CANARY));
    assert!(debug.contains("<redacted>"));

    let mut join = PlaceJoin::default();
    join.place_id = 1;
    join = join
        .with_session_id(CANARY.as_bytes().to_vec())
        .with_random_seed1(CANARY);
    let ticket = PlaceTicket::from_test_parts(FAKE_TICKET.to_vec(), join, 0);
    let debug = format!("{ticket:?}");
    assert!(!debug.contains(CANARY));
    assert!(debug.contains("<redacted>"));

    let join_debug = format!("{:?}", ticket.join());
    assert!(!join_debug.contains(CANARY));
}

#[test]
fn request_and_response_debug_are_redacted() {
    let url = auth::TicketUrl::parse(format!(
        "https://assetgame.roblox.com/Game/Join.ashx?ticket={CANARY}&sig={CANARY}"
    ))
    .expect("url");
    let mut request = auth::TicketHttpRequest::new(Method::Get, url, 1024);
    request
        .headers
        .insert("Cookie", format!(".ROBLOSECURITY={CANARY}"));
    request.headers.insert("X-CSRF-TOKEN", CANARY);
    request.set_body(CANARY.as_bytes().to_vec());
    let request_debug = format!("{request:?}");
    assert!(!request_debug.contains(CANARY));
    assert!(request_debug.contains("assetgame.roblox.com"));
    assert!(request_debug.contains("/Game/Join.ashx"));

    let response = auth::TicketHttpResponse::new(200)
        .with_header("rbx-authentication-ticket", CANARY)
        .with_body(CANARY.as_bytes().to_vec());
    let response_debug = format!("{response:?}");
    assert!(!response_debug.contains(CANARY));
    assert!(response_debug.contains("200"));

    let sanitized = auth::sanitize_url(&format!(
        "https://assetgame.roblox.com/Game/Join.ashx?ticket={CANARY}&sig={CANARY}&placeId=1"
    ));
    assert!(!sanitized.contains(CANARY));
    assert!(sanitized.contains("placeId=1"));

    let transport = TransportError::new(
        TransportErrorKind::Protocol,
        Some("gamejoin.roblox.com"),
        Some("/v1/join-game"),
    );
    assert!(!format!("{transport} {transport:?}").contains(CANARY));
}

#[test]
fn observer_lines_never_carry_secrets() {
    let observer = SharedTrace::default();
    let log = observer.clone();
    let mut provider = make_provider(
        vec![
            csrf_response(CANARY),
            json_response(
                200,
                serde_json::from_slice(&success_body(FAKE_TICKET)).expect("json"),
            ),
        ],
        FakeClock::new(0),
    )
    .with_observer(Box::new(observer));
    let credential = credential(CANARY);
    let ticket = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("ticket");
    assert_eq!(ticket.as_bytes(), FAKE_TICKET);
    let joined = log.0.borrow().lines.join("\n");
    assert!(!joined.contains(CANARY));
    assert!(joined.contains("gamejoin.roblox.com"));
    assert!(joined.contains("/v1/join-game"));
}

#[test]
fn credential_source_precedence_and_errors() {
    let path = temp_path("precedence");
    std::fs::write(&path, ".ROBLOSECURITY=FAKE-FILE-COOKIE\n").expect("write");
    let file = auth::load_credential_with(Some(&path), |_| {
        Some(OsString::from("FAKE-ENVIRONMENT-COOKIE"))
    })
    .expect("file wins");
    assert_eq!(file.len(), "FAKE-FILE-COOKIE".len());
    std::fs::remove_file(&path).expect("remove");

    let environment = auth::load_credential_with(None, |name| {
        assert_eq!(name, auth::CREDENTIAL_ENV);
        Some(OsString::from("FAKE-ENVIRONMENT-COOKIE"))
    })
    .expect("environment");
    assert_eq!(environment.len(), "FAKE-ENVIRONMENT-COOKIE".len());

    assert!(matches!(
        auth::load_credential_with(None, |_| None),
        Err(auth::CredentialError::NoSource)
    ));

    let path = temp_path("invalid");
    std::fs::write(&path, "FAKE;OTHER=COOKIE\n").expect("write");
    assert!(matches!(
        auth::load_credential_with(Some(&path), |_| {
            Some(OsString::from("FAKE-ENVIRONMENT-COOKIE"))
        }),
        Err(auth::CredentialError::Invalid { .. })
    ));
    std::fs::remove_file(&path).expect("remove");
}

#[test]
fn diagnostic_report_prints_only_length_expiry_and_metadata() {
    let mut provider = make_provider(
        vec![json_response(
            200,
            json!({
                "jobId": "00000000-0000-0000-0000-000000000001",
                "status": 2,
                "joinScript": {
                    "ClientTicket": std::str::from_utf8(FAKE_TICKET).expect("ascii"),
                    "PlaceId": 123_456_789i64,
                    "GameId": "00000000-0000-0000-0000-000000000001",
                    "UserId": 1i64,
                    "UserName": "TestUser",
                    "DisplayName": "TestUser",
                    "MembershipType": "None",
                    "AccountAge": 0,
                    "CharacterAppearanceId": 1i64,
                    "UniverseId": 987_654_321i64,
                    "SessionId": CANARY,
                    "RandomSeed1": CANARY,
                    "MachineAddress": "127.0.0.1",
                    "ServerPort": 53640
                },
                "queuePosition": 0
            }),
        )],
        FakeClock::new(1_000),
    );
    let credential = credential("FAKE-COOKIE");
    let ticket = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("ticket");
    let mut out = Vec::new();
    write_ticket_report(&ticket, &mut out).expect("write");
    let text = String::from_utf8(out).expect("utf8");
    assert!(text.contains("ticket_length: 40\n"));
    assert!(text.contains("expires_at_ms: 121000\n"));
    assert!(text.contains("place_id: 123456789\n"));
    assert!(text.contains("job_id: 00000000-0000-0000-0000-000000000001\n"));
    assert!(text.contains("user_id: 1\n"));
    assert!(text.contains("session_id: <redacted>\n"));
    assert!(text.contains("random_seed1: <redacted>\n"));
    assert!(text.contains("server_port: 53640\n"));
    assert!(!text.contains(std::str::from_utf8(FAKE_TICKET).expect("ascii")));
    assert!(!text.contains(CANARY));
}

#[test]
fn join_script_url_fallback_extracts_the_ticket() {
    let script = format!(
        "--rbxsig%FAKE-SIGNATURE%{}",
        json!({
            "ClientTicket": std::str::from_utf8(FAKE_TICKET).expect("ascii"),
            "PlaceId": 123_456_789i64,
            "UserId": 1i64
        })
    );
    let mut provider = make_provider(
        vec![
            json_response(
                200,
                json!({
                    "jobId": "00000000-0000-0000-0000-000000000001",
                    "status": 2,
                    "joinScriptUrl": "https://assetgame.roblox.com/Game/Join.ashx?ticketVersion=2&ticket=FAKE&sig=FAKE"
                }),
            ),
            FakeResponse::new(200)
                .with_header("Content-Type", "text/plain")
                .with_body(script.into_bytes()),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let ticket = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("ticket");
    assert_eq!(ticket.as_bytes(), FAKE_TICKET);
    assert_eq!(provider.http().requests().len(), 2);
    assert_eq!(provider.http().requests()[1].host, "assetgame.roblox.com");
    assert_eq!(provider.http().requests()[1].path, "/Game/Join.ashx");
}

#[test]
fn a_cross_host_redirect_is_refused_before_any_follow_up() {
    let mut provider = make_provider(
        vec![
            FakeResponse::new(307)
                .with_header("Location", "https://evil.example/redirected?ticket=FAKE"),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("refused");
    assert_eq!(error, TicketError::Network);
    assert_eq!(provider.http().requests().len(), 1);
}

#[test]
fn an_allowlisted_redirect_preserves_method_body_and_cookie() {
    let mut provider = make_provider(
        vec![
            FakeResponse::new(307).with_header(
                "Location",
                "https://gamejoin.roblox.com/v1/join-game-redirect",
            ),
            json_response(
                200,
                serde_json::from_slice(&success_body(FAKE_TICKET)).expect("json"),
            ),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let ticket = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("ticket");
    assert_eq!(ticket.as_bytes(), FAKE_TICKET);
    let requests = provider.http().requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].method, Method::Post);
    assert_eq!(requests[1].host, "gamejoin.roblox.com");
    assert_eq!(requests[1].path, "/v1/join-game-redirect");
    assert_eq!(requests[1].body(), requests[0].body());
    assert!(requests[1].has_header("Cookie"));
}

#[test]
fn join_script_url_outside_the_allowlist_is_refused() {
    let mut provider = make_provider(
        vec![json_response(
            200,
            json!({
                "status": 2,
                "joinScriptUrl": "https://evil.example/Game/Join.ashx?ticket=FAKE"
            }),
        )],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("refused");
    assert_eq!(error, TicketError::Network);
    assert_eq!(provider.http().requests().len(), 1);
}

#[test]
fn forbidden_statuses_are_classified() {
    let mut provider = make_provider(vec![json_response(403, error_body(2))], FakeClock::new(0));
    let credential = credential("FAKE-COOKIE");
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("forbidden");
    assert_eq!(error, TicketError::Unauthenticated { code: Some(2) });

    let mut provider = make_provider(vec![json_response(403, error_body(1))], FakeClock::new(0));
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("forbidden");
    assert_eq!(
        error,
        TicketError::Forbidden {
            code: Some(1),
            reason: ForbiddenReason::Origin
        }
    );

    let mut provider = make_provider(vec![json_response(403, error_body(0))], FakeClock::new(0));
    let error = provider
        .place_ticket(&credential, &target(1))
        .expect_err("forbidden");
    assert_eq!(error, TicketError::CsrfRejected);
}

#[test]
fn account_ticket_uses_assertion_csrf_and_negotiation_header() {
    let mut provider = make_provider(
        vec![
            json_response(200, json!({ "clientAssertion": "FAKE-ASSERTION" })),
            csrf_response("FAKE-CSRF-TOKEN"),
            FakeResponse::new(200).with_header("rbx-authentication-ticket", "FAKE-ACCOUNT-TICKET"),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let ticket = provider
        .account_ticket(&credential)
        .expect("account ticket");
    assert_eq!(ticket.as_bytes(), b"FAKE-ACCOUNT-TICKET");
    let requests = provider.http().requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].method, Method::Get);
    assert_eq!(requests[0].path, "/v1/client-assertion");
    assert_eq!(requests[1].method, Method::Post);
    assert_eq!(requests[1].path, "/v1/authentication-ticket");
    assert_eq!(
        requests[1].header("RBXAuthenticationNegotiation"),
        Some("1")
    );
    assert!(!requests[1].has_header("X-CSRF-TOKEN"));
    assert_eq!(requests[2].header("X-CSRF-TOKEN"), Some("FAKE-CSRF-TOKEN"));
    let body: serde_json::Value =
        serde_json::from_slice(requests[1].body()).expect("assertion body");
    assert_eq!(body["clientAssertion"], "FAKE-ASSERTION");
}

#[test]
fn game_join_uses_the_client_user_agent() {
    // The live Game Join endpoint refuses a non-client agent with a
    // well-formed `status: 12` refusal, so the route must carry the official
    // client's agent while the other routes keep rustblox's own.
    let mut provider = make_provider(
        vec![
            csrf_response("FAKE-CSRF-TOKEN"),
            json_response(
                200,
                serde_json::from_slice(&success_body(FAKE_TICKET)).expect("json"),
            ),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("ticket");
    let requests = provider.http().requests();
    let join = requests
        .iter()
        .find(|request| request.path == "/v1/join-game")
        .expect("join request");
    assert_eq!(join.header("User-Agent"), Some(GAME_JOIN_USER_AGENT));

    let mut provider = make_provider(
        vec![
            json_response(200, json!({ "clientAssertion": "FAKE-ASSERTION" })),
            csrf_response("FAKE-CSRF-TOKEN"),
            FakeResponse::new(200).with_header("rbx-authentication-ticket", "FAKE-ACCOUNT-TICKET"),
        ],
        FakeClock::new(0),
    );
    provider
        .account_ticket(&credential)
        .expect("account ticket");
    let requests = provider.http().requests();
    let auth = requests
        .iter()
        .find(|request| request.path == "/v1/authentication-ticket")
        .expect("auth request");
    assert_eq!(auth.header("User-Agent"), Some(DEFAULT_USER_AGENT));
}

#[test]
fn account_ticket_without_a_ticket_header_is_malformed() {
    let mut provider = make_provider(
        vec![
            json_response(200, json!({ "clientAssertion": "FAKE-ASSERTION" })),
            FakeResponse::new(200),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let error = provider.account_ticket(&credential).expect_err("malformed");
    assert_eq!(error, TicketError::MalformedResponse);
}

#[test]
fn a_failed_assertion_downgrades_instead_of_aborting() {
    let mut provider = make_provider(
        vec![
            json_response(500, error_body(0)),
            json_response(500, error_body(0)),
            json_response(500, error_body(0)),
            FakeResponse::new(200).with_header("rbx-authentication-ticket", "FAKE-ACCOUNT-TICKET"),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    let ticket = provider
        .account_ticket(&credential)
        .expect("account ticket");
    assert_eq!(ticket.as_bytes(), b"FAKE-ACCOUNT-TICKET");
    let requests = provider.http().requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[3].body(), b"{}");
}

#[test]
fn a_canned_ticket_reaches_the_join_configuration_without_http() {
    let mut join = PlaceJoin::default();
    join.place_id = 123_456_789;
    join.user_id = Some(1);
    join.machine_address = Some("127.0.0.1".to_owned());
    join.server_port = Some(53640);
    let join = join.with_session_id(b"FAKE-SESSION-ID".to_vec());
    let mut provider = FakeTicketProvider::new(vec![Ok(PlaceTicket::from_test_parts(
        FAKE_TICKET.to_vec(),
        join,
        5_000,
    ))]);
    let http = FakeTicketHttp::new(Vec::new());
    let credential = credential("FAKE-COOKIE");
    let ticket = provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("canned");
    assert_eq!(provider.targets(), &[target(123_456_789)]);
    let config = auth::live_join_config(&ticket).expect("config");
    assert!(config.ticket_is(FAKE_TICKET));
    assert_eq!(config.ticket_len(), FAKE_TICKET.len());
    assert_eq!(config.player_id(), 1);
    assert_eq!(config.session_id_len(), "FAKE-SESSION-ID".len());
    assert!(!format!("{config:?}").contains(std::str::from_utf8(FAKE_TICKET).expect("ascii")));
    assert!(http.requests().is_empty());
    let info: serde_json::Value =
        serde_json::from_slice(config.client_info_json()).expect("client info json");
    // The Android `0x90` document carries device facts and the join-script
    // echo only: no place id, user id or ticket (docs/spec/rtcio-app.md
    // §8.14).
    assert_eq!(info["OsPlatform"], "Android");
    assert_eq!(info["OsPlatformName"], "Android");
    assert_eq!(info["ClientRobloxVersion"], "2.748.0.1527");
    assert!(info.get("placeId").is_none());
    assert!(info.get("ClientTicket").is_none());
}

#[test]
fn csrf_tokens_are_cached_per_credential() {
    let mut provider = make_provider(
        vec![
            csrf_response("FAKE-CSRF-TOKEN"),
            json_response(
                200,
                serde_json::from_slice(&success_body(FAKE_TICKET)).expect("json"),
            ),
            json_response(
                200,
                serde_json::from_slice(&success_body(FAKE_TICKET)).expect("json"),
            ),
        ],
        FakeClock::new(0),
    );
    let credential = credential("FAKE-COOKIE");
    provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("first");
    provider
        .place_ticket(&credential, &target(123_456_789))
        .expect("second");
    let requests = provider.http().requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].header("X-CSRF-TOKEN"), Some("FAKE-CSRF-TOKEN"));
}

#[test]
fn credential_validation_rejects_unsafe_values() {
    assert!(matches!(
        SessionCredential::new(Vec::new()),
        Err(TicketError::NoCredential)
    ));
    for bytes in [
        b"line\nbreak".to_vec(),
        b"carriage\rreturn".to_vec(),
        b"nul\0byte".to_vec(),
        b"two;cookies".to_vec(),
        "non-ascii-é".as_bytes().to_vec(),
    ] {
        assert!(matches!(
            SessionCredential::new(bytes),
            Err(TicketError::InvalidCredential)
        ));
    }
}

#[test]
fn job_ids_are_bounded() {
    assert!(JobId::new("00000000-0000-0000-0000-000000000001").is_ok());
    assert!(JobId::new("").is_err());
    assert!(JobId::new("line\nbreak").is_err());
}

#[test]
#[ignore = "needs network and a credential"]
fn live_place_ticket_when_the_environment_is_set() {
    let Ok(credential) = auth::load_credential(None) else {
        return;
    };
    let place_id = std::env::var("RUSTBLOX_LIVE_PLACE_ID")
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(1818);
    let mut provider =
        LiveTicketProvider::new(auth::UreqTicketHttp::new(), auth::SystemTicketClock);
    let ticket = provider
        .place_ticket(&credential, &PlaceTarget::matchmaking(place_id))
        .expect("live place ticket");
    assert!(!ticket.is_empty());
}

fn temp_path(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "rustblox-auth-ticket-{}-{tag}-{sequence}",
        std::process::id()
    ))
}
