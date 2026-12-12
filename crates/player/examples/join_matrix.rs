//! Dev-only live probe: vary the Game Join request shape and report which
//! transport-visible fields the service returns.
//!
//! It never writes credential or join material to disk and never prints a
//! ticket, session value or key value; it prints only field presence, lengths
//! and the transport-selection fields (ports, booleans, host names).
//!
//! ```sh
//! cargo run -p player --example join_matrix -- \
//!     --place 920587237 --credential-file .roblosecurity --row baseline
//! ```
//!
//! Rows are named shapes in `ROWS`; `--extra k=v,k=v` adds body fields and
//! `--header name=value` adds request headers, so a matrix can be driven from
//! the shell without a rebuild. `--all` runs every row with one request each.

// Dev-only diagnostics: the path/body tables are kept as readable tuples and
// the ureq error type is passed by value rather than boxed.
#![allow(clippy::result_large_err, clippy::type_complexity)]

use std::error::Error;
use std::io::Read as _;
use std::time::Duration;

use serde_json::{Map, Value, json};

const JOIN_HOST: &str = "https://gamejoin.roblox.com";
const UA_WININET: &str = "Roblox/WinInet";

/// Named request shapes. Every row starts from the current rustblox body and
/// adds exactly the fields the row names.
const ROWS: &[&str] = &[
    "baseline",
    "attempt-id",
    "attempt-origin",
    "join-origin",
    "play-together",
    "channel",
    "client-version-header",
    "ua-client",
    "ua-android",
    "no-ua-override",
    "pop-forced",
    "pop-probe",
    "game-join-context",
    "team-test-flag",
    "isolated-context",
    "is-teleport",
    "tracker-nonzero",
    "no-tracker",
    "no-teleport-field",
    "minimal",
    "old-client-version",
    "spec-flags",
];

fn main() -> Result<(), Box<dyn Error>> {
    let mut place = 920_587_237i64;
    let mut credential_file = None;
    let mut rows: Vec<String> = Vec::new();
    let mut extra: Vec<(String, Value)> = Vec::new();
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut path = "/v1/join-game".to_owned();
    let mut all = false;
    let mut launcher = false;
    let mut instance = false;
    let mut game_id: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--place" => place = args.next().ok_or("--place needs a value")?.parse()?,
            "--credential-file" => credential_file = args.next(),
            "--row" => rows.push(args.next().ok_or("--row needs a name")?),
            "--all" => all = true,
            "--launcher" => launcher = true,
            "--instance" => instance = true,
            "--game-id" => game_id = args.next(),
            "--path" => path = args.next().ok_or("--path needs a path")?,
            "--extra" => {
                let list = args.next().ok_or("--extra needs k=v[,k=v]")?;
                for pair in list.split(',') {
                    let (key, value) = pair.split_once('=').ok_or("--extra needs k=v")?;
                    let parsed = match value {
                        "true" => json!(true),
                        "false" => json!(false),
                        "null" => Value::Null,
                        other => match other.parse::<i64>() {
                            Ok(number) => json!(number),
                            Err(_) => json!(other),
                        },
                    };
                    extra.push((key.to_owned(), parsed));
                }
            }
            "--header" => {
                let pair = args.next().ok_or("--header needs name=value")?;
                let (name, value) = pair.split_once('=').ok_or("--header needs name=value")?;
                headers.push((name.to_owned(), value.to_owned()));
            }
            "--help" | "-h" => {
                println!(
                    "usage: join_matrix --place <ID> --credential-file <FILE> \
                     (--row <NAME> ... | --all | --launcher | --instance) \
                     [--extra k=v,...] [--header name=value ...] \
                     [--path /v1/join-game] [--game-id <uuid>]"
                );
                println!("rows: {}", ROWS.join(" "));
                return Ok(());
            }
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let credential_file = credential_file.ok_or("--credential-file is required")?;
    if rows.is_empty() && !all && !launcher && !instance {
        return Err("--row, --all or --launcher is required".into());
    }
    if all {
        rows = ROWS.iter().map(|name| (*name).to_owned()).collect();
    }
    let mut cookie = std::fs::read(credential_file)?;
    while cookie.last().is_some_and(|byte| byte.is_ascii_whitespace()) {
        cookie.pop();
    }
    if launcher {
        return launcher_probe(&cookie, place, game_id.as_deref());
    }
    if instance {
        return instance_probe(&cookie, place);
    }

    println!(
        "{:<24} {:>3} {:<4} {:<6} {:<6} {:<7} {:<6} {:<5} {:<6} {:<6} extra",
        "row", "st", "nsPort", "nsTok", "nsCfg", "udmux", "tok", "eph", "cpk", "port"
    );
    for row in &rows {
        match run_row(&cookie, place, row.as_str(), &path, &extra, &headers) {
            Ok(report) => println!("{row:<24} {report}"),
            Err(error) => println!("{row:<24} error: {error}"),
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    Ok(())
}

fn post_json(
    agent: &ureq::Agent,
    cookie: &str,
    url: &str,
    body: &Value,
) -> Result<Value, Box<dyn Error>> {
    let bytes = serde_json::to_vec(body)?;
    let send = |csrf: Option<&str>| {
        let mut call = agent
            .post(url)
            .set("Cookie", &format!(".ROBLOSECURITY={cookie}"))
            .set("User-Agent", UA_WININET)
            .set("Accept", "application/json")
            .set("Content-Type", "application/json")
            .set("Origin", "https://www.roblox.com")
            .set("Referer", "https://www.roblox.com/");
        if let Some(token) = csrf {
            call = call.set("X-CSRF-TOKEN", token);
        }
        call.send_bytes(&bytes)
    };
    let response = match send(None) {
        Ok(response) => response,
        Err(ureq::Error::Status(403, response)) => {
            let token = response.header("x-csrf-token").map(str::to_owned);
            match token {
                Some(token) => match send(Some(&token)) {
                    Ok(response) => response,
                    Err(ureq::Error::Status(_, response)) => response,
                    Err(error) => return Err(error.into()),
                },
                None => response,
            }
        }
        Err(ureq::Error::Status(_, response)) => response,
        Err(error) => return Err(error.into()),
    };
    Ok(serde_json::from_slice(&read_body(response)?)?)
}

fn join_summary(
    agent: &ureq::Agent,
    cookie: &str,
    status: u16,
    value: &Value,
) -> Result<String, Box<dyn Error>> {
    let mut notes = response_notes(value);
    let join = if let Some(script) = value.get("joinScript").filter(|v| !v.is_null()) {
        script.clone()
    } else if let Some(url) = value.get("joinScriptUrl").and_then(Value::as_str) {
        notes.push("fetched".to_owned());
        fetch_script(agent, cookie, url)?
    } else {
        return Ok(format!("{status:>3} no joinScript {}", notes.join(" ")));
    };
    let mut line = summary(status, &join);
    for key in [
        "TokenGenAlgorithm",
        "PepperId",
        "DirectServerReturn",
        "RccVersion",
        "DataCenterId",
        "GameId",
        "PlaceId",
    ] {
        if let Some(item) = join.get(key) {
            line.push_str(&format!(" {key}={item}"));
        }
    }
    if let Some(cfg) = join.get("NetStackConfig").and_then(Value::as_str) {
        line.push_str(&format!(" cfg={}", describe_config(cfg)));
    }
    if let Some(doc) = join.get("ClientPublicKeyData").and_then(Value::as_str) {
        line.push_str(&format!(" keydoc={}", describe_keydoc(doc)));
    }
    Ok(format!("{line} {}", notes.join(" ")))
}

fn instance_probe(cookie: &[u8], place: i64) -> Result<(), Box<dyn Error>> {
    let cookie = std::str::from_utf8(cookie)?;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build();
    let base = json!({"placeId": place, "isTeleport": false, "browserTrackerId": 0});
    let first = post_json(
        &agent,
        cookie,
        "https://gamejoin.roblox.com/v1/join-game",
        &base,
    )?;
    let Some(job) = first.get("jobId").and_then(Value::as_str) else {
        return Err("first join had no jobId".into());
    };
    println!(
        "standard {:<20} {}",
        job,
        join_summary(&agent, cookie, 200, &first)?
    );
    let body = json!({
        "placeId": place,
        "gameId": job,
        "browserTrackerId": 0,
        "gameJoinAttemptId": "00000000-0000-4000-8000-000000000000",
    });
    let second = post_json(
        &agent,
        cookie,
        "https://gamejoin.roblox.com/v1/join-game-instance",
        &body,
    )?;
    let status = second.get("status").and_then(Value::as_i64);
    println!(
        "instance {:<20} {}",
        format!("{job} {status:?}"),
        join_summary(&agent, cookie, 200, &second)?
    );
    Ok(())
}

fn launcher_probe(cookie: &[u8], place: i64, game_id: Option<&str>) -> Result<(), Box<dyn Error>> {
    let cookie = std::str::from_utf8(cookie)?;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build();
    let request = match game_id {
        Some(job) => format!(
            "RequestGameJob&placeId={place}&gameId={job}&isPartyLeader=false&gender=&isTeleport=false"
        ),
        None => format!("RequestGame&placeId={place}&isPartyLeader=false&gender=&isTeleport=false"),
    };
    let url = format!(
        "https://www.roblox.com/game/PlaceLauncher.ashx?request={request}&browserTrackerId=0&isPlayTogetherGame=false"
    );
    let response = agent
        .get(&url)
        .set("Cookie", &format!(".ROBLOSECURITY={cookie}"))
        .set("User-Agent", UA_WININET)
        .set("Accept", "application/json")
        .call();
    let (status, body) = match response {
        Ok(response) => (response.status(), read_body(response)?),
        Err(ureq::Error::Status(status, response)) => (status, read_body(response)?),
        Err(error) => return Err(error.into()),
    };
    let value: Value = serde_json::from_slice(&body)?;
    let mut notes = response_notes(&value);
    let join = if let Some(script) = value.get("joinScript").filter(|v| !v.is_null()) {
        Some(script.clone())
    } else if let Some(url) = value.get("joinScriptUrl").and_then(Value::as_str) {
        notes.push("fetched".to_owned());
        Some(fetch_script(&agent, cookie, url)?)
    } else {
        None
    };
    match join {
        Some(join) => {
            let mut line = summary(status, &join);
            for key in [
                "TokenGenAlgorithm",
                "PepperId",
                "DirectServerReturn",
                "RccVersion",
                "DataCenterId",
            ] {
                if let Some(item) = join.get(key) {
                    line.push_str(&format!(" {key}={item}"));
                }
            }
            if let Some(cfg) = join.get("NetStackConfig").and_then(Value::as_str) {
                line.push_str(&format!(" cfg={}", describe_config(cfg)));
            }
            if let Some(doc) = join.get("ClientPublicKeyData").and_then(Value::as_str) {
                line.push_str(&format!(" keydoc={}", describe_keydoc(doc)));
            }
            println!("launcher {line} {}", notes.join(" "));
        }
        None => println!("launcher {status} no joinScript {}", notes.join(" ")),
    }
    Ok(())
}

fn read_body(response: ureq::Response) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(4 << 20)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn run_row(
    cookie: &[u8],
    place: i64,
    row: &str,
    path: &str,
    extra: &[(String, Value)],
    headers: &[(String, String)],
) -> Result<String, Box<dyn Error>> {
    let cookie = std::str::from_utf8(cookie)?;
    let (body, row_headers) = shape(row, place)?;
    let url = format!("{JOIN_HOST}{path}");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build();
    let mut ua = UA_WININET.to_owned();
    for (name, value) in row_headers.iter().chain(headers) {
        if name.eq_ignore_ascii_case("user-agent") {
            ua = value.clone();
        }
    }
    let send = |body: &[u8],
                csrf: Option<&str>|
     -> Result<(u16, Option<String>, Vec<u8>), Box<dyn Error>> {
        let mut call = agent
            .post(&url)
            .set("Cookie", &format!(".ROBLOSECURITY={cookie}"))
            .set("User-Agent", &ua)
            .set("Accept", "application/json")
            .set("Content-Type", "application/json")
            .set("Origin", "https://www.roblox.com")
            .set("Referer", "https://www.roblox.com/");
        for (name, value) in row_headers.iter().chain(headers) {
            if name.eq_ignore_ascii_case("user-agent") {
                continue;
            }
            call = call.set(name, value);
        }
        if let Some(token) = csrf {
            call = call.set("X-CSRF-TOKEN", token);
        }
        let response = match call.send_bytes(body) {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(error)) => return Err(error.into()),
        };
        let status = response.status();
        let csrf = response.header("x-csrf-token").map(str::to_owned);
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(4 << 20)
            .read_to_end(&mut bytes)?;
        Ok((status, csrf, bytes))
    };
    let mut body = body;
    for (key, value) in extra {
        body.insert(key.clone(), value.clone());
    }
    let bytes = serde_json::to_vec(&Value::Object(body))?;
    let (mut status, mut csrf, mut response) = send(&bytes, None)?;
    if status == 403
        && let Some(token) = csrf.take()
    {
        (status, csrf, response) = send(&bytes, Some(&token))?;
    }
    let _ = csrf;
    let value: Value = serde_json::from_slice(&response)?;
    let mut notes: Vec<String> = Vec::new();
    let join_value = if let Some(script) = value.get("joinScript").filter(|v| !v.is_null()) {
        notes.push("inline".to_owned());
        Some(script.clone())
    } else if let Some(url) = value.get("joinScriptUrl").and_then(Value::as_str) {
        let script = fetch_script(&agent, cookie, url)?;
        notes.push("fetched".to_owned());
        Some(script)
    } else {
        None
    };
    if let Some(data) = value.get("statusData").filter(|v| !v.is_null()) {
        notes.push(format!("statusData={data}"));
    }
    let Some(join) = join_value else {
        let keys: Vec<&str> = value
            .as_object()
            .map(|map| map.keys().map(String::as_str).collect())
            .unwrap_or_default();
        notes.push(format!("resp={}", keys.join(",")));
        return Ok(format!("{status:>3} no joinScript     {}", notes.join(" ")));
    };
    let mut line = summary(status, &join);
    let mut top: Vec<&str> = join
        .as_object()
        .map(|map| map.keys().map(String::as_str).collect())
        .unwrap_or_default();
    top.sort_unstable();
    if let Some(cfg) = join.get("NetStackConfig").and_then(Value::as_str) {
        notes.push(format!("cfg={}", describe_config(cfg)));
    }
    if let Some(doc) = join.get("ClientPublicKeyData").and_then(Value::as_str) {
        notes.push(format!("keydoc={}", describe_keydoc(doc)));
    }
    if let Some(fqdn) = join.get("GameFqdn").and_then(Value::as_str) {
        notes.push(format!("fqdn={fqdn}"));
    }
    for key in [
        "TokenGenAlgorithm",
        "PepperId",
        "DirectServerReturn",
        "RccVersion",
        "DataCenterId",
        "BaseUrl",
    ] {
        if let Some(item) = join.get(key) {
            notes.push(format!("{key}={item}"));
        }
    }
    if let Some(script) = join.get("SessionId").and_then(Value::as_str) {
        notes.push(format!("session={}b", script.len()));
    }
    if let Some(ephemeral) = join.get("EphemeralEarlyPubKey").and_then(Value::as_str) {
        notes.push(format!(
            "eph_enc={:?}",
            ephemeral.chars().take(0).collect::<String>()
        ));
    }
    notes.extend(response_notes(&value));
    if std::env::var_os("JOIN_MATRIX_TOP").is_some() {
        line.push_str(&format!(" top={}", top.join(",")));
    }
    Ok(format!("{line} {}", notes.join(" ")))
}

/// Builds the row's body and any extra headers.
fn shape(
    row: &str,
    place: i64,
) -> Result<(Map<String, Value>, Vec<(String, String)>), Box<dyn Error>> {
    let mut body = Map::new();
    body.insert("placeId".to_owned(), json!(place));
    body.insert("isTeleport".to_owned(), json!(false));
    body.insert("browserTrackerId".to_owned(), json!(0));
    let mut headers: Vec<(String, String)> = Vec::new();
    match row {
        "baseline" => {}
        "attempt-id" => {
            body.insert(
                "gameJoinAttemptId".to_owned(),
                json!("00000000-0000-4000-8000-000000000000"),
            );
        }
        "attempt-origin" => {
            body.insert("joinAttemptOrigin".to_owned(), json!("PlayButton"));
        }
        "join-origin" => {
            body.insert("joinOrigin".to_owned(), json!("PlayButton"));
        }
        "play-together" => {
            body.insert("isPlayTogetherGame".to_owned(), json!(false));
        }
        "channel" => {
            body.insert("channelName".to_owned(), json!("production"));
        }
        "client-version-header" => {
            headers.push((
                "Roblox-Client-Version".to_owned(),
                "0.750.0.7502041".to_owned(),
            ));
        }
        "ua-client" => {
            headers.push(("User-Agent".to_owned(), "Roblox/WinInet".to_owned()));
        }
        "ua-android" => {
            headers.push((
                "User-Agent".to_owned(),
                "Roblox/Android/2.748.0.1527".to_owned(),
            ));
        }
        "no-ua-override" => {
            headers.push(("User-Agent".to_owned(), "Roblox/WinInet".to_owned()));
        }
        "pop-forced" => {
            body.insert("forcedPop".to_owned(), json!("lax"));
        }
        "pop-probe" => {
            body.insert(
                "popUdpProbeReport".to_owned(),
                json!({"version": 1, "probes": []}),
            );
        }
        "game-join-context" => {
            body.insert(
                "gameJoinContext".to_owned(),
                json!({"isPlayTogetherGame": false}),
            );
        }
        "team-test-flag" => {
            body.insert("isTeamTest".to_owned(), json!(false));
        }
        "isolated-context" => {
            body.insert("isolationContext".to_owned(), json!(""));
        }
        "is-teleport" => {
            body.insert("isTeleport".to_owned(), json!(true));
        }
        "tracker-nonzero" => {
            body.insert("browserTrackerId".to_owned(), json!(1234567890i64));
        }
        "no-tracker" => {
            body.remove("browserTrackerId");
        }
        "no-teleport-field" => {
            body.remove("isTeleport");
        }
        "minimal" => {
            body.remove("isTeleport");
            body.remove("browserTrackerId");
        }
        "old-client-version" => {
            body.insert("clientVersion".to_owned(), json!("0.745.0.7451137"));
            body.insert("deviceProfile".to_owned(), json!("PC"));
        }
        "spec-flags" => {
            body.insert("supportsRbxTransport".to_owned(), json!(false));
            body.insert("rbxTransportEnabled".to_owned(), json!(false));
            body.insert("useRbxTransportEnabled".to_owned(), json!(false));
            body.insert("transport".to_owned(), json!("RakNet"));
            body.insert("supportedTransports".to_owned(), json!(["raknet"]));
            body.insert("clientVersion".to_owned(), json!("0.745.0.7451137"));
        }
        other => return Err(format!("unknown row {other}").into()),
    }
    Ok((body, headers))
}

const TRACKED: &[(&str, &str)] = &[
    ("netstack_port", "NetStackPort"),
    ("netstack_token", "NetStackTokenValue"),
    ("netstack_config", "NetStackConfig"),
    ("udmux", "UdmuxEndpoints"),
    ("token", "TokenValue"),
    ("ephemeral", "EphemeralEarlyPubKey"),
    ("keydoc", "ClientPublicKeyData"),
    ("server_port", "ServerPort"),
    ("machine", "MachineAddress"),
];

fn summary(status: u16, join: &Value) -> String {
    let mut line = format!("{status:>3}");
    for (label, field) in TRACKED {
        let cell = match join.get(*field) {
            None | Some(Value::Null) => "-".to_owned(),
            Some(Value::String(text)) => match *label {
                "netstack_port" | "server_port" => text.clone(),
                "ephemeral" | "keydoc" | "netstack_config" => format!("{}b", text.len()),
                _ => "s".to_owned(),
            },
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::Array(items)) => format!("{}x", items.len()),
            Some(Value::Object(map)) => format!("{}k", map.len()),
            Some(Value::Bool(flag)) => flag.to_string(),
        };
        line.push_str(&format!(" {:<6}", cell));
    }
    line
}

fn response_notes(value: &Value) -> Vec<String> {
    let mut notes = Vec::new();
    for (key, item) in value.as_object().into_iter().flatten() {
        if key == "joinScript" || key == "statusData" {
            continue;
        }
        match item {
            Value::String(text) if text.len() > 120 => {
                notes.push(format!("{key}=str:{}b", text.len()));
            }
            Value::Object(map) => {
                notes.push(format!(
                    "{key}{{{}}}",
                    map.keys().cloned().collect::<Vec<_>>().join(",")
                ));
            }
            other => notes.push(format!("{key}={other}")),
        }
    }
    notes
}

fn fetch_script(agent: &ureq::Agent, cookie: &str, url: &str) -> Result<Value, Box<dyn Error>> {
    let response = agent
        .get(url)
        .set("Cookie", &format!(".ROBLOSECURITY={cookie}"))
        .set("User-Agent", UA_WININET)
        .call()?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(4 << 20)
        .read_to_end(&mut bytes)?;
    let body = bytes
        .strip_prefix(b"\xEF\xBB\xBF")
        .unwrap_or(&bytes)
        .to_vec();
    let text = String::from_utf8_lossy(&body).into_owned();
    let text = if let Some(rest) = text.trim_start().strip_prefix("--rbxsig%") {
        match rest.split_once('%') {
            Some((_, rest)) => rest.to_owned(),
            None => return Err("join signature terminator missing".into()),
        }
    } else {
        text
    };
    Ok(serde_json::from_str(&text)?)
}

/// Names the applications and version ids in the key document; never values.
fn describe_keydoc(text: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return "unparsed".to_owned();
    };
    let Some(apps) = value.get("applications").and_then(Value::as_object) else {
        let keys: Vec<&str> = value
            .as_object()
            .map(|map| map.keys().map(String::as_str).collect())
            .unwrap_or_default();
        return format!("no-apps:{}", keys.join(","));
    };
    let mut parts = Vec::new();
    for (name, app) in apps {
        let send = app.get("send").and_then(Value::as_i64);
        let receive = app.get("receive").and_then(Value::as_i64);
        let ids: Vec<String> = app
            .get("versions")
            .and_then(Value::as_array)
            .map(|versions| {
                versions
                    .iter()
                    .map(|entry| {
                        let id = entry.get("id").and_then(Value::as_i64);
                        let allowed = entry.get("allowed").and_then(Value::as_bool);
                        match (id, allowed) {
                            (Some(id), Some(allowed)) => format!("{id}:{allowed}"),
                            (Some(id), None) => format!("{id}"),
                            (None, _) => "?".to_owned(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        parts.push(format!(
            "{name}(send={send:?},recv={receive:?},ids=[{}])",
            ids.join(",")
        ));
    }
    parts.join(";")
}

/// Describes `NetStackConfig` keys and caps; never key text.
fn describe_config(text: &str) -> String {
    let text = percent_decode(text);
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return format!("unparsed:{}b", text.len());
    };
    let keys: Vec<String> = value
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, item)| match (key.as_str(), item) {
                    ("caps", Value::String(caps)) => format!("caps={caps}"),
                    ("caps", Value::Number(number)) => format!("caps={number}"),
                    (name, Value::String(text)) => format!("{name}:{}b", text.len()),
                    (name, other) => format!("{name}={other}"),
                })
                .collect()
        })
        .unwrap_or_default();
    keys.join(",")
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            out.push(high << 4 | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
