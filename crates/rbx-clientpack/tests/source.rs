//! Synthetic tests for the Studio source fetcher.

use std::collections::HashMap;
use std::sync::Mutex;

use rbx_clientpack::{
    FetchRequest, FetchResponse, PackageManifest, SourceError, SourceTransport, StudioVersion,
    download_package, fetch_manifest, unpack_luapackages, unpack_scripts, verify_package,
};

struct Fake {
    responses: HashMap<String, (u16, Vec<u8>)>,
    requests: Mutex<Vec<String>>,
}

impl Fake {
    fn new(responses: impl IntoIterator<Item = (String, (u16, Vec<u8>))>) -> Self {
        Self {
            responses: responses.into_iter().collect(),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("not poisoned").clone()
    }
}

impl SourceTransport for Fake {
    fn fetch(&self, request: FetchRequest<'_>) -> Result<FetchResponse, SourceError> {
        self.requests
            .lock()
            .expect("not poisoned")
            .push(request.url.to_owned());
        let (status, bytes) = self
            .responses
            .get(request.url)
            .cloned()
            .unwrap_or((404, Vec::new()));
        if bytes.len() as u64 > request.max_bytes {
            return Err(SourceError::Transport("response too large".to_owned()));
        }
        Ok(FetchResponse { status, bytes })
    }
}

fn manifest_text(script_md5: &str, luapackages_md5: &str) -> String {
    format!(
        "v0\nextracontent-scripts.zip\n{script_md5}\n{script_size}\n{script_unpacked}\n\
         extracontent-luapackages.zip\n{luapackages_md5}\n{luapackages_size}\n{luapackages_unpacked}\n",
        script_size = 4,
        script_unpacked = 10,
        luapackages_size = 4,
        luapackages_unpacked = 20,
    )
}

#[test]
fn resolves_the_version_endpoint() {
    let body = br#"{"version":"0.750.0.7502041","clientVersionUpload":"version-1c723b482cbb4ba4"}"#;
    let fake = Fake::new([(
        "https://clientsettingscdn.roblox.com/v2/client-version/WindowsStudio64".to_owned(),
        (200, body.to_vec()),
    )]);
    let version = StudioVersion::resolve(&fake).expect("resolves");
    assert_eq!(version.version(), "0.750.0.7502041");
    assert_eq!(version.upload(), "version-1c723b482cbb4ba4");
    assert_eq!(version.cache_key(), "0.750.0.7502041");
    assert_eq!(
        version.package_url("extracontent-scripts.zip"),
        "https://setup.rbxcdn.com/version-1c723b482cbb4ba4-extracontent-scripts.zip"
    );
}

#[test]
fn an_empty_dotted_version_uses_the_pinned_label() {
    let body = br#"{"clientVersionUpload":"version-1c723b482cbb4ba4"}"#;
    let fake = Fake::new([(
        "https://clientsettingscdn.roblox.com/v2/client-version/WindowsStudio64".to_owned(),
        (200, body.to_vec()),
    )]);
    let version = StudioVersion::resolve(&fake).expect("resolves");
    assert_eq!(version.version(), "0.750.0.7502041");
    assert_eq!(version.upload(), "version-1c723b482cbb4ba4");
}

#[test]
fn a_hash_override_uses_the_pinned_label() {
    let fake = Fake::new([]);
    let version =
        StudioVersion::resolve_override(&fake, "1c723b482cbb4ba4").expect("resolves override");
    assert_eq!(version.version(), "0.750.0.7502041");
    assert_eq!(version.upload(), "version-1c723b482cbb4ba4");
    assert!(fake.requests().is_empty());
}

#[test]
fn a_dotted_override_checks_the_endpoint() {
    let body = br#"{"version":"0.751.0.7512042","clientVersionUpload":"version-abcdef0123456789"}"#;
    let fake = Fake::new([(
        "https://clientsettingscdn.roblox.com/v2/client-version/WindowsStudio64".to_owned(),
        (200, body.to_vec()),
    )]);
    let version =
        StudioVersion::resolve_override(&fake, "0.751.0.7512042").expect("resolves override");
    assert_eq!(version.version(), "0.751.0.7512042");
    assert_eq!(version.upload(), "version-abcdef0123456789");
}

#[test]
fn fetch_manifest_and_verify_download() {
    let scripts = b"abcd";
    let scripts_md5 = "e2fc714c4727ee9395f324cd2e7f331f";
    let luapackages_md5 = "f14adf7f70b2b5d9f4b9fdd0ff1e4cfa";
    let manifest = manifest_text(scripts_md5, luapackages_md5);
    let version = StudioVersion::from_upload("1c723b482cbb4ba4").expect("version");
    let fake = Fake::new([
        (version.manifest_url(), (200, manifest.into_bytes())),
        (
            "https://setup.rbxcdn.com/version-1c723b482cbb4ba4-extracontent-scripts.zip".to_owned(),
            (200, scripts.to_vec()),
        ),
    ]);
    let parsed = fetch_manifest(&fake, &version).expect("manifest");
    let entry = parsed
        .get("extracontent-scripts.zip")
        .expect("scripts entry");
    assert_eq!(entry.md5_hex(), scripts_md5);
    assert_eq!(entry.packed_size, 4);
    let downloaded = download_package(&fake, &version, entry).expect("download");
    assert_eq!(downloaded, scripts);
    verify_package(&downloaded, entry).expect("verifies");

    let mut corrupted = downloaded;
    corrupted[0] ^= 0xff;
    assert!(matches!(
        verify_package(&corrupted, entry),
        Err(SourceError::Md5Mismatch { .. })
    ));
}

#[test]
fn rejects_an_inconsistent_dotted_override() {
    let body = br#"{"version":"0.751.0.7512042","clientVersionUpload":"version-abcdef0123456789"}"#;
    let fake = Fake::new([(
        "https://clientsettingscdn.roblox.com/v2/client-version/WindowsStudio64".to_owned(),
        (200, body.to_vec()),
    )]);
    let error = StudioVersion::resolve_override(&fake, "0.749.0.7492040").expect_err("mismatch");
    assert!(matches!(error, SourceError::Version(_)));
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len();
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&(offset as u32).to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let directory_offset = out.len();
    out.extend_from_slice(&central);
    let directory_size = out.len() - directory_offset;
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(directory_size as u32).to_le_bytes());
    out.extend_from_slice(&(directory_offset as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn unpacks_scripts_with_backslashes_and_directories() {
    let archive = zip(&[
        ("\\", b""),
        ("\\CoreScripts\\", b""),
        ("CoreScripts\\StarterScript.lua", b"return 1"),
        ("PlayerScripts\\PlayerScriptsLoader.rbxp", b"{}"),
    ]);
    let tree = unpack_scripts(&archive).expect("unpacks");
    assert_eq!(tree.len(), 2);
    assert_eq!(tree.files()[0].path, "CoreScripts/StarterScript.lua");
    assert_eq!(tree.files()[0].bytes, b"return 1");
    assert_eq!(
        tree.files()[1].path,
        "PlayerScripts/PlayerScriptsLoader.rbxp"
    );
    assert_eq!(tree.total_bytes(), 10);
}

#[test]
fn unpacks_luapackages_below_the_contract_root() {
    let archive = zip(&[
        ("\\Packages\\", b""),
        ("Packages\\ApolloClient.lua", b"return require(...)"),
        ("README.md", b"read me"),
    ]);
    let tree = unpack_luapackages(&archive).expect("unpacks");
    let paths: Vec<&str> = tree.files().iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "LuaPackages/Packages/ApolloClient.lua",
            "LuaPackages/README.md"
        ]
    );
}

#[test]
fn rejects_traversal_and_unknown_script_roots() {
    let traversal = zip(&[("CoreScripts\\..\\evil.lua", b"x")]);
    assert!(matches!(
        unpack_scripts(&traversal),
        Err(SourceError::UnsafeEntry { .. })
    ));
    let unknown = zip(&[("Modules\\Thing.lua", b"x")]);
    assert!(matches!(
        unpack_scripts(&unknown),
        Err(SourceError::UnexpectedEntry { .. })
    ));
}

#[test]
fn parses_a_manifest_with_large_unrelated_packages() {
    let manifest = format!(
        "v0\nBuiltInPlugins.zip\n{}\n99388708\n300000000\n",
        "0".repeat(32)
    );
    let parsed = PackageManifest::parse(manifest.as_bytes()).expect("parses");
    assert_eq!(
        parsed.get("BuiltInPlugins.zip").expect("entry").packed_size,
        99_388_708
    );
}

#[test]
fn rejects_a_small_manifest() {
    assert!(matches!(
        PackageManifest::parse(b"v0\nextracontent-scripts.zip\n"),
        Err(SourceError::Manifest(_))
    ));
}
