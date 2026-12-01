use collector_app::{
    Catalog, CollectionListChange, CollectionListPort, CollectionService, CommandContext,
    CreateAssetCommand, CreateCollectionCommand, CreateCollectionList, SaveItemCommand,
    UpdateCollectionList, UploadFile,
};
use collector_core::*;
use collector_modules::Registry;
use collector_store::Store;
use std::{fs, io::Write, path::Path, process::Command, sync::Arc};

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

fn invoke(config: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_collector-server"))
        .arg("--config")
        .arg(config)
        .args(args)
        .output()
        .unwrap()
}
fn success(output: std::process::Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn archive_export_cli_preserves_history_unknown_data_artwork_and_lists_with_fresh_access() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("original");
    let state = root.path().join("original-state");
    let config = root.path().join("original.toml");
    fs::write(
        &config,
        format!("archive = {archive:?}\nstate = {state:?}\n"),
    )
    .unwrap();
    let original = Arc::new(Store::open(&archive, &state).unwrap());
    let _user = original
        .create_user("original-owner", "an original long password", true)
        .unwrap();
    let (_, authenticated) = original
        .login(
            "original-owner",
            "an original long password",
            "export source",
        )
        .unwrap();
    let service = CollectionService::new(original.clone(), Arc::new(Registry::builtins()));
    let collection = service
        .create_collection(
            &authenticated,
            CreateCollectionCommand {
                name: "Export shelf".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &CommandContext::new("create-export-collection").unwrap(),
        )
        .unwrap();
    let collection_id = collection.id;
    let item_id = ItemId::new();
    let saved = service
        .save_item(
            &authenticated.principal,
            item_id,
            SaveItemCommand {
                collection_id,
                title: "Exported Game".into(),
                subtitle: String::new(),
                identity_link: ItemIdentityLink::None,
                domain: ModuleData {
                    module: ModuleId("org.junk.games".into()),
                    schema_version: 1,
                    payload: RawJson::from_json(r#"{"z":1e+02,"a":null,"ordered":[3,2,1]}"#)
                        .unwrap(),
                },
                identity: IdentityState::Unidentified,
                translations: vec![],
                identifiers: vec![],
                wishlist: false,
            },
            Revision(0),
            &CommandContext::new("save-export-item").unwrap(),
        )
        .unwrap();
    let upload_bytes = b"disc-one\n";
    let upload = service
        .create_upload(
            &authenticated.principal,
            item_id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "disc-1.bin".into(),
                bytes: ByteLength(upload_bytes.len() as u64),
                sha256: Some(Digest::sha256(upload_bytes).hex),
            }],
            &CommandContext::new("upload-export-file").unwrap(),
        )
        .unwrap();
    service
        .upload_chunk(&authenticated.principal, upload.id, 0, 0, upload_bytes)
        .unwrap();
    service
        .commit_upload(
            &authenticated.principal,
            upload.id,
            &CommandContext::new("commit-export-file").unwrap(),
        )
        .unwrap();
    service
        .create_asset(
            &authenticated.principal,
            CreateAssetCommand {
                collection_id,
                subject: AssetSubject::Item { item_id },
                kind: AssetKind::Cover,
                visibility: Visibility::Shared,
                alt_text: "Exported cover".into(),
            },
            TINY_PNG,
            &CommandContext::new("create-export-cover").unwrap(),
        )
        .unwrap();
    service
        .verify_integrity(
            &authenticated.principal,
            item_id,
            &CommandContext::new("verify-export-item").unwrap(),
        )
        .unwrap();
    let identity = original.server_id().unwrap();
    fs::create_dir(state.join("tls")).unwrap();
    fs::write(
        state.join("tls/key.pem"),
        b"private key sentinel never exported",
    )
    .unwrap();
    fs::write(
        state.join("uploads/private-scratch"),
        b"unfinished private upload",
    )
    .unwrap();
    fs::create_dir(archive.join("unknown-empty")).unwrap();
    let unknown = b"{\"z\":1e+02,\"a\":null,\"ordered\":[3,2,1]}";
    fs::write(archive.join("future-record.json"), unknown).unwrap();
    let list = service
        .create_collection_list(
            &authenticated.principal,
            collection_id,
            CreateCollectionList {
                kind: None,
                name: "Preserved order".into(),
            },
            &CommandContext::new("create-export-list").unwrap(),
        )
        .unwrap();
    let mut revision = list.revision;
    for index in 0..2 {
        revision = service
            .update_collection_list(
                &authenticated.principal,
                collection_id,
                list.id,
                UpdateCollectionList {
                    expected_revision: revision,
                    change: CollectionListChange::Append {
                        item_id,
                        source_representation_id: None,
                        track_position: None,
                    },
                },
                &CommandContext::new(format!("append-{index}")).unwrap(),
            )
            .unwrap()
            .revision;
    }
    let expected_list = serde_json::to_value(original.collection_list(list.id).unwrap()).unwrap();
    let expected_item = serde_json::to_value(original.item(item_id).unwrap()).unwrap();
    let expected_evidence = serde_json::to_value(original.evidence(item_id).unwrap()).unwrap();
    let export = root.path().join("portable");
    assert!(
        !invoke(
            &config,
            &["export-archive", "--destination", export.to_str().unwrap()]
        )
        .status
        .success()
    );
    assert!(!export.exists()); // A running source cannot be exported through another process.
    drop(service);
    drop(original);
    success(invoke(
        &config,
        &["export-archive", "--destination", export.to_str().unwrap()],
    ));
    let missing_config = root.path().join("not-a-config.toml");
    success(invoke(
        &missing_config,
        &[
            "validate-archive-export",
            "--export",
            export.to_str().unwrap(),
        ],
    ));
    let inventory = collector_store::validate_archive_export(&export).unwrap();
    assert!(
        inventory
            .files
            .iter()
            .all(|file| file.path.starts_with("archive/") && !file.path.ends_with(".writer.lock"))
    );
    assert!(!export.join("state").exists() && !export.join("collector.toml").exists());
    assert!(export.join("archive/unknown-empty").is_dir());
    assert_eq!(
        fs::read(export.join("archive/future-record.json")).unwrap(),
        unknown
    );
    // A later ordinary source write cannot become part of the frozen export.
    let original = Arc::new(Store::open(&archive, &state).unwrap());
    let service = CollectionService::new(original.clone(), Arc::new(Registry::builtins()));
    let later = service
        .create_collection_list(
            &authenticated.principal,
            collection_id,
            CreateCollectionList {
                kind: None,
                name: "Created after export".into(),
            },
            &CommandContext::new("after-export").unwrap(),
        )
        .unwrap();
    let imported_archive = root.path().join("fresh-archive");
    let imported_state = root.path().join("fresh-state");
    let imported_config = root.path().join("fresh.toml");
    // Import needs neither the source installation nor its config/private state;
    // the original may keep running once its offline export has completed.
    success(invoke(
        &missing_config,
        &[
            "import-archive",
            "--export",
            export.to_str().unwrap(),
            "--archive",
            imported_archive.to_str().unwrap(),
        ],
    ));
    assert!(!imported_state.exists() && !missing_config.exists());
    for file in &inventory.files {
        let local = file.path.strip_prefix("archive/").unwrap();
        assert_eq!(
            fs::read(imported_archive.join(local)).unwrap(),
            fs::read(export.join(&file.path)).unwrap(),
            "{local}"
        );
    }
    fs::write(
        &imported_config,
        format!("archive = {imported_archive:?}\nstate = {imported_state:?}\n"),
    )
    .unwrap();
    let mut setup = Command::new(env!("CARGO_BIN_EXE_collector-server"))
        .arg("--config")
        .arg(&imported_config)
        .args(["setup", "--username", "new-owner"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        setup.stdin.take().unwrap(),
        "a fresh sufficiently long password"
    )
    .unwrap();
    success(setup.wait_with_output().unwrap());
    let imported = Store::open(&imported_archive, &imported_state).unwrap();
    imported.reindex().unwrap();
    assert_ne!(imported.server_id().unwrap(), identity);
    assert!(
        imported
            .login(
                "original-owner",
                "an original long password",
                "old credentials"
            )
            .is_err()
    );
    let (_, new_owner) = imported
        .login(
            "new-owner",
            "a fresh sufficiently long password",
            "new account",
        )
        .unwrap();
    assert!(
        imported
            .collections(new_owner.principal.user_id)
            .unwrap()
            .is_empty()
    );
    assert!(imported.collection_list(later.id).is_err());
    assert_eq!(
        serde_json::to_value(imported.item(item_id).unwrap()).unwrap(),
        expected_item
    );
    assert_eq!(
        serde_json::to_value(imported.evidence(item_id).unwrap()).unwrap(),
        expected_evidence
    );
    assert_eq!(
        serde_json::to_value(imported.collection_list(list.id).unwrap()).unwrap(),
        expected_list
    );
    assert!(!imported_state.join("uploads/private-scratch").exists());
    assert_ne!(
        fs::read(imported_state.join("tls/key.pem")).unwrap(),
        b"private key sentinel never exported"
    );
    drop(imported);
    let discovered = success(invoke(&imported_config, &["unowned-collections"]));
    assert!(discovered.contains(&collection_id.to_string()));
    success(invoke(
        &imported_config,
        &[
            "recover-collection-owner",
            "--collection-id",
            &collection_id.to_string(),
            "--username",
            "new-owner",
        ],
    ));
    let imported = Store::open(&imported_archive, &imported_state).unwrap();
    assert_eq!(
        Catalog::role(&imported, new_owner.principal.user_id, collection_id).unwrap(),
        Role::Owner
    );
    assert_eq!(
        imported.collections(new_owner.principal.user_id).unwrap()[0].id,
        collection_id
    );
    collector_store::validate_archive_export(&export).unwrap();
}
