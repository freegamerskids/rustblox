//! Synthetic pack tests: no Roblox bytes, no network.

use std::collections::BTreeMap;

use rbx_clientpack::{COMPILED_SOURCE_MAGIC, Error, Format, InstanceClass, Source};
use rbx_formats::{Item, Tree};
use rbx_variant::{Ref, Variant};

fn compiled_source(version: u8, types: u8) -> Vec<u8> {
    let mut bytes = COMPILED_SOURCE_MAGIC.to_vec();
    bytes.push(version);
    bytes.push(types);
    // One string-table entry.
    bytes.push(1);
    bytes.push(4);
    bytes.extend_from_slice(b"mod");
    // End of the user-data mapping.
    bytes.push(0);
    // One function of two bytes, main index zero.
    bytes.push(1);
    bytes.push(2);
    bytes.push(0);
    bytes.push(0);
    bytes.push(0);
    // The opaque trailer.
    bytes.extend_from_slice(&[0xaa; 24]);
    bytes
}

struct Builder {
    tree: Tree,
    next: u64,
}

impl Builder {
    fn new() -> Self {
        Self {
            tree: Tree::default(),
            next: 1,
        }
    }

    fn add(
        &mut self,
        class: &str,
        name: &str,
        parent: Option<Ref>,
        properties: BTreeMap<String, Variant>,
    ) -> Ref {
        let referent = Ref::new(self.next).expect("non-zero");
        self.next += 1;
        let mut all = properties;
        all.insert("Name".to_owned(), Variant::String(name.to_owned()));
        self.tree.items.insert(
            referent,
            Item {
                referent,
                class: class.to_owned(),
                properties: all,
                children: Vec::new(),
                parent,
            },
        );
        match parent {
            Some(parent) => self
                .tree
                .items
                .get_mut(&parent)
                .expect("parent exists")
                .children
                .push(referent),
            None => self.tree.roots.push(referent),
        }
        referent
    }

    fn finish(self) -> Vec<u8> {
        let mut bytes = Vec::new();
        rbx_formats::binary::write(&self.tree, &mut bytes).expect("synthetic model writes");
        bytes
    }
}

fn script(builder: &mut Builder, name: &str, parent: Ref, source: Variant) -> Ref {
    let mut properties = BTreeMap::new();
    properties.insert("Source".to_owned(), source);
    properties.insert(
        "AttributesSerialize".to_owned(),
        Variant::String(String::new()),
    );
    builder.add("ModuleScript", name, Some(parent), properties)
}

fn patch_model(compiled: Vec<u8>) -> Vec<u8> {
    let mut builder = Builder::new();
    let root = builder.add("Folder", "PatchRoot", None, BTreeMap::new());
    let core_scripts = builder.add("Folder", "CoreScripts", Some(root), BTreeMap::new());
    script(
        &mut builder,
        "StarterScript",
        core_scripts,
        Variant::BinaryString(compiled),
    );
    let data_model = builder.add("Folder", "DataModelInstances", Some(root), BTreeMap::new());
    let core_gui = builder.add("Folder", "CoreGui", Some(data_model), BTreeMap::new());
    let gui = builder.add("Folder", "RobloxGui", Some(core_gui), BTreeMap::new());
    let mut properties = BTreeMap::new();
    properties.insert("Source".to_owned(), Variant::String("return 1".to_owned()));
    builder.add("LocalScript", "TextModule", Some(gui), properties);
    let core_packages = builder.add("Folder", "CorePackages", Some(data_model), BTreeMap::new());
    let mut properties = BTreeMap::new();
    properties.insert("Source".to_owned(), Variant::String(String::new()));
    builder.add("Script", "Empty", Some(core_packages), properties);
    builder.finish()
}

fn single_script_model(source: Variant) -> Vec<u8> {
    let mut builder = Builder::new();
    let root = builder.add("Folder", "PatchRoot", None, BTreeMap::new());
    let scripts = builder.add("Folder", "CoreScripts", Some(root), BTreeMap::new());
    script(&mut builder, "Only", scripts, source);
    builder.finish()
}

fn standalone_model() -> Vec<u8> {
    let mut builder = Builder::new();
    let root = builder.add("Folder", "AbilityManagerActor", None, BTreeMap::new());
    script(
        &mut builder,
        "Actor",
        root,
        Variant::String("return {}".to_owned()),
    );
    builder.finish()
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
fn flattens_a_patch_root_and_decodes_compiled_source() {
    let model = patch_model(compiled_source(14, 3));
    let pack = rbx_clientpack::pack_from_model(&model, "Test").expect("parses");
    assert!(pack.patch_root);
    assert_eq!(pack.name, "Test");
    assert_eq!(pack.origin, "Test.rbxm");

    let paths: Vec<&str> = pack
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "CoreScripts",
            "CoreScripts/StarterScript",
            "CoreGui",
            "CoreGui/RobloxGui",
            "CoreGui/RobloxGui/TextModule",
            "CorePackages",
            "CorePackages/Empty",
        ]
    );
    let starter = &pack.entries[1];
    assert_eq!(starter.raw_path, "PatchRoot/CoreScripts/StarterScript");
    assert_eq!(starter.class, InstanceClass::ModuleScript);
    let Some(Source::Bytecode(bytecode)) = &starter.source else {
        panic!("expected bytecode");
    };
    assert_eq!(bytecode.version, 14);
    assert_eq!(bytecode.types_version, 3);
    assert_eq!(bytecode.trailer_len, 24);
    assert_eq!(bytecode.container()[0], 14);
    assert_eq!(bytecode.container()[1], 3);
    assert_eq!(bytecode.trailer(), &[0xaa; 24]);

    let text = &pack.entries[4];
    assert_eq!(text.class, InstanceClass::LocalScript);
    assert_eq!(text.source, Some(Source::Text("return 1".to_owned())));
    assert_eq!(pack.entries[6].class, InstanceClass::Script);
    assert_eq!(pack.entries[6].source, Some(Source::Text(String::new())));

    let stats = pack.stats();
    assert_eq!(stats.instances, 7);
    assert_eq!(stats.folders, 4);
    assert_eq!(stats.scripts, 3);
    assert_eq!(stats.text_sources, 2);
    assert_eq!(stats.bytecode_sources, 1);
    assert_eq!(stats.bytecode_versions, BTreeMap::from([(14u8, 1usize)]));
}

#[test]
fn keeps_the_root_of_a_standalone_model() {
    let model = standalone_model();
    let pack = rbx_clientpack::pack_from_model(&model, "Actor").expect("parses");
    assert!(!pack.patch_root);
    let paths: Vec<&str> = pack
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(paths, ["AbilityManagerActor", "AbilityManagerActor/Actor"]);
}

#[test]
fn rejects_an_unsupported_bytecode_version() {
    let model = single_script_model(Variant::BinaryString(compiled_source(3, 3)));
    let error = rbx_clientpack::pack_from_model(&model, "Test").expect_err("version 3 is rejected");
    assert!(matches!(
        error,
        Error::UnsupportedBytecodeVersion { version: 3, .. }
    ));
}

#[test]
fn rejects_an_unsupported_type_version() {
    let model = single_script_model(Variant::BinaryString(compiled_source(14, 9)));
    let error = rbx_clientpack::pack_from_model(&model, "Test").expect_err("types version 9");
    assert!(matches!(
        error,
        Error::UnsupportedTypesVersion { version: 9, .. }
    ));
}

#[test]
fn rejects_a_truncated_container() {
    let mut source = compiled_source(14, 3);
    source.truncate(source.len() - 10);
    let model = single_script_model(Variant::BinaryString(source));
    let error = rbx_clientpack::pack_from_model(&model, "Test").expect_err("truncated");
    assert!(matches!(error, Error::InvalidBytecode { .. }));
}

#[test]
fn rejects_an_unrecognized_binary_source() {
    let model = single_script_model(Variant::BinaryString(b"not a compiled chunk".to_vec()));
    let error = rbx_clientpack::pack_from_model(&model, "Test").expect_err("unrecognized");
    assert!(matches!(error, Error::UnsupportedSourceEncoding { .. }));
}

#[test]
fn rejects_unknown_input() {
    let error = rbx_clientpack::extract(b"not a client").expect_err("unknown format");
    assert!(matches!(error, Error::UnsupportedFormat { .. }));
}

#[test]
fn recognizes_a_client_binary_without_embedded_content() {
    let mut macho = vec![0xcf, 0xfa, 0xed, 0xfe];
    macho.extend_from_slice(&[0u8; 64]);
    let extraction = rbx_clientpack::extract(&macho).expect("Mach-O");
    assert_eq!(extraction.format, Format::MachO);
    assert!(extraction.packs.is_empty());
}

#[test]
fn reads_a_patch_model_from_a_zip_with_backslash_names() {
    let model = patch_model(compiled_source(14, 3));
    let archive = zip(&[("ExtraContent\\models\\Test\\Test.rbxm", &model)]);
    let extraction = rbx_clientpack::extract(&archive).expect("zip");
    assert_eq!(extraction.format, Format::Zip);
    assert_eq!(extraction.packs.len(), 1);
    assert_eq!(extraction.packs[0].name, "Test");
}

#[test]
fn ignores_non_patch_models_in_an_archive() {
    let model = standalone_model();
    let archive = zip(&[("assets/content/avatar/AbilityManagerActor.rbxm", &model)]);
    let extraction = rbx_clientpack::extract(&archive).expect("zip");
    assert!(extraction.packs.is_empty());
}

#[test]
fn detects_an_android_application_and_reads_its_entries() {
    let manifest = b"<manifest versionName=\"0.750.0.7502041\"/>";
    let archive = zip(&[
        ("AndroidManifest.xml", manifest),
        ("classes.dex", b"dex magic"),
        ("assets/ExtraContent/models/Test/Test.rbxm", &[][..]),
    ]);
    let archive = rbx_clientpack::ZipArchive::parse(&archive).expect("zip");
    assert!(archive.is_android_application());
    assert_eq!(
        archive.client_version().expect("version scan"),
        Some("0.750.0.7502041".to_owned())
    );
    assert_eq!(
        archive.entries()[2].name(),
        "assets/ExtraContent/models/Test/Test.rbxm"
    );
    assert_eq!(
        &*archive.read(&archive.entries()[0]).expect("read"),
        manifest
    );
}

#[test]
fn reads_zip64_sizes_through_the_locator() {
    let model = patch_model(compiled_source(14, 3));
    let mut archive = zip(&[("UniversalApp/UniversalApp.rbxm", &model)]);
    let eocd = archive.len() - 22;
    let directory_size = u32::from_le_bytes(archive[eocd + 12..eocd + 16].try_into().unwrap());
    let directory_offset = u32::from_le_bytes(archive[eocd + 16..eocd + 20].try_into().unwrap());
    archive.truncate(eocd);

    let zip64_offset = archive.len() as u64;
    archive.extend_from_slice(b"PK\x06\x06");
    archive.extend_from_slice(&44u64.to_le_bytes());
    archive.extend_from_slice(&45u16.to_le_bytes());
    archive.extend_from_slice(&45u16.to_le_bytes());
    archive.extend_from_slice(&0u32.to_le_bytes());
    archive.extend_from_slice(&0u32.to_le_bytes());
    archive.extend_from_slice(&1u64.to_le_bytes());
    archive.extend_from_slice(&1u64.to_le_bytes());
    archive.extend_from_slice(&(directory_size as u64).to_le_bytes());
    archive.extend_from_slice(&(directory_offset as u64).to_le_bytes());

    archive.extend_from_slice(b"PK\x06\x07");
    archive.extend_from_slice(&0u32.to_le_bytes());
    archive.extend_from_slice(&zip64_offset.to_le_bytes());
    archive.extend_from_slice(&1u32.to_le_bytes());

    archive.extend_from_slice(b"PK\x05\x06");
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&0xffffu16.to_le_bytes());
    archive.extend_from_slice(&0xffffu16.to_le_bytes());
    archive.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
    archive.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());

    let parsed = rbx_clientpack::ZipArchive::parse(&archive).expect("zip64 parses");
    assert_eq!(parsed.entries().len(), 1);
    assert_eq!(parsed.entries()[0].name(), "UniversalApp/UniversalApp.rbxm");
    assert_eq!(
        &*parsed.read(&parsed.entries()[0]).expect("stored payload"),
        model.as_slice()
    );
}

#[test]
fn rejects_a_malformed_zip() {
    let error = rbx_clientpack::ZipArchive::parse(b"PK\x03\x04 truncated").expect_err("malformed");
    assert!(matches!(error, rbx_clientpack::ZipError::MissingEnd));
}
