use super::*;
use crate::files::{atomic_bytes, atomic_json, read_json};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{fs, path::Path};
use tempfile::{TempDir, tempdir};

const KEY: &str = "fixture-private-value-1";
const KEY2: &str = "fixture-private-value-2";
const CONFIG: &str = ".config/pdf2zh/config.v3.toml";
const OLD_CONFIG: &str = r#"# keep the exact source, including comments
openai = true
term_openaicompatible = true
[translation]
custom_system_prompt = "旧版提示"
[openai_detail]
openai_model = "archived-model"
openai_api_key = "fixture-private-value-1"
openai_base_url = "https://test.invalid/v1/"
[term_openaicompatible_detail]
term_openai_compatible_model = "archived-term-model"
term_openai_compatible_base_url = "https://term.invalid/v1/"
term_openai_compatible_api_key = "fixture-private-value-2"
[extension]
secret_token = "fixture-private-value-3"
label = "retained"
"#;

fn start(tmp: &TempDir) -> Result<Store> {
    let home = tmp.path().join("home");
    recover(&home, &tmp.path().join("legacy"))?;
    let mut store = Store::open(&home, &tmp.path().join("downloads"))?;
    initialize(&mut store)?;
    Ok(store)
}

fn fresh() -> Result<(TempDir, Store)> {
    let tmp = tempdir()?;
    let store = start(&tmp)?;
    Ok((tmp, store))
}

fn file() -> Value {
    json!({"page_count":10})
}

fn check_clean(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            check_clean(&path)?;
        } else {
            assert!(
                !String::from_utf8_lossy(&fs::read(&path)?).contains("fixture-private-value"),
                "{}",
                path.display()
            );
        }
    }
    Ok(())
}

#[test]
fn cli_schema_and_provider_fields() -> Result<()> {
    let value = defaults();
    assert_eq!(schema::parse(&schema::encode(&value)?)?, value);
    assert_eq!(
        model(&json!({}))?["translate_engine_settings"]["translate_engine_type"],
        "SiliconFlowFree"
    );
    assert_eq!(services().len(), 24);
    assert_eq!(schema::ENGINES.iter().filter(|e| e.llm).count(), 14);
    for (k, kind) in [
        ("term_openai_enable_json_mode", "bool"),
        ("azure_api_key", "str"),
        ("openaicompatible", "bool"),
        ("input_files", "list"),
        ("report_interval", "float"),
        ("max_pages_per_part", "int"),
        ("term_pool_max_workers", "int"),
        ("term_num_predict", "int"),
        ("cli_translator_timeout", "str"),
    ] {
        assert_eq!(field_type(k), kind, "{k}");
    }
    for e in schema::ENGINES.iter() {
        let mut cfg = json!({});
        let key = if e.name == "TencentMechineTranslation" {
            "fixture-user:fixture-private-value-1"
        } else {
            KEY
        };
        let url = if e.url.is_some() {
            "https://example.invalid/v1/"
        } else {
            ""
        };
        profile::apply(
            &mut cfg,
            &json!({"service":e.name,"model":"test-model","base_url":url}),
            key,
        )?;
        if e.name == "CLITranslator" {
            cfg["clitranslator_detail"]["clitranslator_command"] = json!("test-cmd --flag");
        }
        let model = model(&cfg)?;
        let detail = &model["translate_engine_settings"];
        assert_eq!(detail["translate_engine_type"], e.name);
        assert_eq!(model["translation"]["no_auto_extract_glossary"], !e.llm);
        if let Some(field) = e.model {
            assert_eq!(detail[field], "test-model");
        }
        if let Some(field) = e.key {
            assert_eq!(detail[field], KEY);
            assert!(vault::secret(field));
        }
        if e.name == "TencentMechineTranslation" {
            assert_eq!(detail["tencentcloud_secret_id"], "fixture-user");
        }
        if e.name == "QwenMt" {
            assert!(
                detail["ali_domains"]
                    .as_str()
                    .unwrap()
                    .contains("scientific paper")
            );
        }
        if e.name == "CLITranslator" {
            assert_eq!(detail["clitranslator_command"], "test-cmd --flag");
        }
        let mut scrubbed = model;
        vault::scrub(&mut scrubbed, true);
        assert!(!scrubbed.to_string().contains(KEY));
        assert!(!scrubbed.to_string().contains("test-cmd"));
    }
    Ok(())
}

#[test]
fn legacy_migration_keeps_archived_bytes_and_term_credentials() -> Result<()> {
    let tmp = tempdir()?;
    let old = tmp.path().join("legacy/home");
    atomic_bytes(&old.join(CONFIG), OLD_CONFIG.as_bytes())?;
    atomic_json(
        &old.join(".config/pdf2zh/ui-prefs.json"),
        &json!({"auto_update":false}),
    )?;
    let store = start(&tmp)?;
    assert_eq!(fs::read_to_string(old.join(CONFIG))?, OLD_CONFIG);
    let marker = read_json(&store.home.join("config/migration-v1.json"))?;
    assert_eq!(marker["phase"], "committed");
    let archive = Path::new(marker["config"][0]["backup"].as_str().unwrap());
    assert_eq!(
        migrate::restore(&store.home, archive)?,
        OLD_CONFIG.as_bytes()
    );
    let public = get(&store)?;
    assert_eq!(public["auto_update"], false);
    assert_eq!(public["model"], "archived-model");
    assert_eq!(public["api_key_set"], true);
    assert!(!public.to_string().contains(KEY));
    assert_eq!(config(&store)?["extension"]["label"], "retained");
    let mut store = start(&tmp)?;
    let current = active_config(&store.home)?;
    let (options, worker) = task(&store, &file(), &json!({}), None)?;
    assert_eq!(worker["translate_engine_settings"]["openai_api_key"], KEY);
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_api_key"],
        KEY2
    );
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_model"],
        "archived-term-model"
    );
    assert_eq!(worker, model(&current)?);
    assert!(!options.to_string().contains("fixture-private-value"));
    assert_eq!(options["term_credential_provider"], "OpenAICompatible");
    put(
        &mut store,
        &json!({"api_key":"rotated","model":"new","custom_system_prompt":"新提示"}),
    )?;
    let old = json!({"options":options});
    let (retry, model) = task(&store, &file(), &json!({}), Some(&old))?;
    assert_eq!(retry, options);
    assert_eq!(
        model["translate_engine_settings"]["openai_api_key"],
        "rotated"
    );
    assert_eq!(
        model["translate_engine_settings"]["openai_model"],
        "archived-model"
    );
    assert_eq!(model["translation"]["custom_system_prompt"], "旧版提示");
    assert_eq!(
        model["term_extraction_engine_settings"]["openai_compatible_api_key"],
        KEY2
    );
    put(
        &mut store,
        &json!({"api_key":"new-origin-key","base_url":"https://new.invalid/v1"}),
    )?;
    assert!(
        task(&store, &file(), &json!({}), Some(&old))
            .unwrap_err()
            .is::<Conflict>()
    );
    check_clean(&store.home)
}

#[test]
fn native_plaintext_redaction_and_authentication() -> Result<()> {
    let tmp = tempdir()?;
    atomic_bytes(&tmp.path().join("home").join(CONFIG), OLD_CONFIG.as_bytes())?;
    let store = start(&tmp)?;
    check_clean(&store.home)?;
    let encrypted = vault::seal(&store.home, KEY)?;
    assert_eq!(vault::open(&store.home, &encrypted)?, KEY);
    let mut invalid = encrypted.clone().into_bytes();
    let index = invalid.len() - 6;
    invalid[index] = if invalid[index] == b'A' { b'B' } else { b'A' };
    assert!(vault::open(&store.home, std::str::from_utf8(&invalid)?).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let key = store.home.join("config/.credentials.key");
        assert_eq!(fs::metadata(&key)?.mode() & 0o777, 0o600);
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644))?;
        assert!(vault::open(&store.home, &encrypted).is_err());
    }
    Ok(())
}

#[test]
fn channels_drafts_origins_and_revision() -> Result<()> {
    let (tmp, mut store) = fresh()?;
    let old = channels(&store)["active_id"].clone();
    let draft = json!({"name":"demo","service":"OpenAICompatible","base_url":"https://Gateway.invalid/v1/chat/completions/",
        "model":"old-model","api_key":KEY,"activate":false});
    let saved = save_channel(&mut store, &draft)?;
    assert_eq!(saved["active_id"], old);
    assert!(!saved.to_string().contains(KEY));
    let id = saved["saved_id"].as_str().unwrap();
    assert_eq!(
        profile::find(&store.state["channels"], id)?["base_url"],
        "https://gateway.invalid/v1"
    );
    assert!(
        save_channel(&mut store, &draft)
            .unwrap_err()
            .is::<Conflict>()
    );
    activate(&mut store, id)?;
    let mut edit = channels(&store)["profiles"][1].clone();
    edit["action"] = json!("models");
    edit["model"] = json!("");
    assert_eq!(draft_probe(&store, &edit)?["api_key"], KEY);
    edit["model"] = json!("new-model");
    edit["base_url"] = json!("https://gateway.invalid:443/another/");
    save_channel(&mut store, &edit)?;
    let error = task(
        &store,
        &file(),
        &json!({"channel_id":id,"channel_revision":1}),
        None,
    )
    .unwrap_err();
    assert!(error.is::<Conflict>());
    let (options, private) = task(
        &store,
        &file(),
        &json!({"channel_id":id,"channel_revision":2}),
        None,
    )?;
    assert_eq!(
        private["translate_engine_settings"]["openai_compatible_api_key"],
        KEY
    );
    assert!(!options.to_string().contains(KEY));
    for address in [
        "http://gateway.invalid",
        "https://other.invalid",
        "https://gateway.invalid:8443",
        "file:///tmp/path",
        "https://user@example.invalid",
        "http://a/?key=private",
        "https://a#f",
        "https://a\\b",
    ] {
        edit["base_url"] = json!(address);
        assert!(save_channel(&mut store, &edit).is_err(), "{address}");
        assert!(draft_probe(&store, &edit).is_err(), "{address}");
    }
    assert!(delete_channel(&mut store, id).is_err());
    let mut clear = channels(&store)["profiles"][1].clone();
    clear["activate"] = json!(false);
    clear["api_key"] = json!("");
    assert!(save_channel(&mut store, &clear).is_err());
    assert_eq!(channels(&store)["profiles"][1]["api_key_set"], true);
    activate(&mut store, old.as_str().unwrap())?;
    save_channel(&mut store, &clear)?;
    let mut store = start(&tmp)?;
    assert_eq!(channels(&store)["profiles"][1]["api_key_set"], false);
    assert!(activate(&mut store, id).is_err());
    store.state["tasks"]["test"] = json!({"id":"test","status":"queued","options":options});
    assert!(delete_channel(&mut store, id).unwrap_err().is::<Conflict>());
    store.state["tasks"]["test"]["status"] = json!("done");
    delete_channel(&mut store, id)?;
    assert_eq!(channels(&store)["profiles"].as_array().unwrap().len(), 1);
    check_clean(&store.home)
}

#[test]
fn guarded_settings_require_the_same_active_channel_and_revision() -> Result<()> {
    let (_tmp, mut store) = fresh()?;
    let initial = get(&store)?;
    let old_id = &initial["active_channel_id"];
    let channel = put(
        &mut store,
        &json!({
            "channel":{"name":"Chat","service":"OpenAI","api_key":KEY,"model":"x"}
        }),
    )?;
    let id = &channel["active_channel_id"];
    let revision = &channel["active_channel_revision"];
    let valid = json!({
        "expected_channel_id":id,"expected_channel_revision":revision,
        "provider_options":{"openai_timeout":"42"}
    });
    let bytes = fs::read(store.home.join(CONFIG))?;
    for guard in [
        json!({"expected_channel_id":id}),
        json!({"expected_channel_revision":revision}),
        json!({"expected_channel_id":old_id,"expected_channel_revision":revision}),
        json!({"expected_channel_id":id,"expected_channel_revision":0}),
        json!({"expected_channel_id":id,"expected_channel_revision":true}),
        json!({"expected_channel_id":null,"expected_channel_revision":revision}),
    ] {
        let mut request = guard;
        request["qps"] = json!(90);
        assert!(put(&mut store, &request).unwrap_err().is::<Conflict>());
        assert_eq!(fs::read(store.home.join(CONFIG))?, bytes);
        assert_eq!(get(&store)?, channel);
    }
    let saved = put(&mut store, &valid)?;
    assert_eq!(saved["provider_options"]["openai_timeout"], "42");
    put(&mut store, &json!({"model":"new-model"}))?;
    assert!(put(&mut store, &valid).unwrap_err().is::<Conflict>());
    activate(&mut store, old_id.as_str().unwrap())?;
    assert!(put(&mut store, &valid).unwrap_err().is::<Conflict>());
    check_clean(&store.home)
}

#[test]
fn changes_are_atomic_and_task_options_are_complete() -> Result<()> {
    let (tmp, mut store) = fresh()?;
    let settings = put(
        &mut store,
        &json!({
            "lang_in":"English","lang_out":"简体中文","watermark_output_mode":"both",
            "qps":41,"resource_tier":"eco","auto_update":false,"pool_max_workers":2,
            "save_mode":"source","custom_system_prompt":"keep equations","primary_font_family":"宋体",
            "channel":{"name":"Chat","service":"OpenAI","api_key":KEY,"model":"x"}
        }),
    )?;
    assert_eq!(settings["active_channel_name"], "Chat");
    assert_eq!(settings["primary_font_family"], "serif");
    assert_eq!(settings["lang_out"], "zh-CN");
    assert_eq!(settings["effective_policy"]["api_qps_cap"], 2);
    assert_eq!(settings["requested_qps"], 41);
    assert_eq!(settings["qps"], 41);
    assert_eq!(settings["auto_update"], false);
    assert!(task(&store, &file(), &json!({}), None).is_err());
    let file = json!({"page_count":10,"source_directory":tmp.path()});
    let (opts, worker) = task(
        &store,
        &file,
        &json!({"auto_export":true,"pages":"2,4-","no_mono":true,"lang_in":"自动检测"}),
        None,
    )?;
    assert_eq!(opts["export_dir"], json!(tmp.path()));
    assert_eq!(opts["resource_policy"], settings["effective_policy"]);
    assert_eq!(opts["lang_in"], "auto");
    assert_eq!(opts["no_mono"], true);
    assert_eq!(opts["auto_export"], true);
    assert_eq!(worker["pdf"]["pages"], "2,4-");
    assert_eq!(
        worker["translation"]["custom_system_prompt"],
        "keep equations"
    );
    let initial = store.state.clone();
    for invalid in [
        json!({"qps":true}),
        json!({"qps":0}),
        json!({"qps":1001}),
        json!({"qps":1.5}),
        json!({"pool_max_workers":1025}),
        json!({"resource_tier":"unlimited"}),
        json!({"auto_update":0}),
        json!({"save_mode":"invalid"}),
        json!({"no_dual":true,"no_mono":true}),
        json!({"download_dir":"relative"}),
        json!({"watermark_output_mode":"hidden"}),
        json!({"lang_out":"auto"}),
        json!({"lang_in":"foo bar"}),
        json!({"primary_font_family":"invalid!"}),
        json!({"channel":{"name":"bad","service":"OpenAI","model":"x"}}),
        json!({"model":"x","api_key":""}),
        json!({"api_key":KEY,"base_url":"ftp://example.invalid"}),
    ] {
        assert!(put(&mut store, &invalid).is_err(), "{invalid}");
        assert_eq!(store.state, initial);
    }
    for invalid in [
        json!({"auto_export":"true"}),
        json!({"no_mono":"false"}),
        json!({"auto_term_extraction":0}),
        json!({"pages":"11"}),
        json!({"pages":"x"}),
        json!({"pages":12}),
        json!({"lang_out":"auto"}),
        json!({"channel_id":"no-such-channel"}),
        json!({"channel_revision":true}),
    ] {
        assert!(task(&store, &file, &invalid, None).is_err(), "{invalid}");
    }
    assert_eq!(get(&start(&tmp)?)?, settings);
    check_clean(&store.home)
}

#[test]
fn journal_recovers_legacy_and_protected_settings() -> Result<()> {
    let (tmp, store) = fresh()?;
    let config = store.home.join(CONFIG);
    let journal = store.home.join("config/settings-transaction.private.json");
    let record = store.home.join("config/desktop-state.json");
    let original = fs::read(&config)?;
    for encrypted in [false, true] {
        let mut previous = STANDARD.encode(&original);
        if encrypted {
            previous = vault::seal(&store.home, &previous)?;
        }
        let old = &store.state;
        atomic_json(
            &journal,
            &json!({
                "phase":"prepared","sealed":encrypted,"config_before":previous,
                "prefs_before":old["prefs"],"channels_before":old["channels"]
            }),
        )?;
        let mut partial = old.clone();
        partial["prefs"]["requested_qps"] = json!(999);
        partial["channels"] = Value::Null;
        atomic_json(&record, &partial)?;
        atomic_bytes(&config, b"invalid data")?;
        let recovered = start(&tmp)?;
        assert_eq!(recovered.state, store.state);
        assert_eq!(fs::read(&config)?, original);
        assert!(!journal.exists());
    }
    atomic_json(&journal, &json!({"phase":"committed"}))?;
    start(&tmp)?;
    assert!(!journal.exists());
    atomic_json(
        &journal,
        &json!({"phase":"prepared","config_before":"invalid!","prefs_before":{}}),
    )?;
    assert!(start(&tmp).is_err());
    assert!(journal.exists());
    assert_eq!(fs::read(&config)?, original);
    Ok(())
}

#[test]
fn moved_portable_profile_rebinds_only_its_verified_files() -> Result<()> {
    let tmp = tempdir()?;
    let legacy = tmp.path().join("legacy");
    atomic_bytes(&legacy.join("home").join(CONFIG), OLD_CONFIG.as_bytes())?;
    let mut store = start(&tmp)?;
    upload_glossary(&mut store, "术语.csv", b"one,first\ntwo,second\n")?;
    let (mut opts, _) = task(&store, &file(), &json!({}), None)?;
    let previous = store.home.clone();
    let before = fs::read(previous.join(CONFIG))?;
    let current = tmp.path().join("移动后的 home");
    drop(store);
    fs::rename(&previous, &current)?;
    let cli = active_config(&current)?;
    let local_csv = Path::new(cli["translation"]["glossaries"].as_str().unwrap());
    assert!(local_csv.starts_with(&current) && local_csv.is_file());
    assert_eq!(fs::read(current.join(CONFIG))?, before);
    assert_eq!(cli["openai_detail"]["openai_api_key"], KEY);

    let marker = current.join("config/migration-v1.json");
    let original = read_json(&marker)?;
    let mut altered = original.clone();
    altered["config"][0]["original_identity"]["sha256"] = json!("wrong");
    atomic_json(&marker, &altered)?;
    assert!(recover(&current, &legacy).is_err());
    assert_eq!(read_json(&marker)?, altered);
    altered = original.clone();
    altered["config"][0]["target"] = json!(tmp.path().join("unrelated").join(CONFIG));
    atomic_json(&marker, &altered)?;
    assert!(recover(&current, &legacy).is_err());
    assert_eq!(read_json(&marker)?, altered);
    atomic_json(&marker, &original)?;
    recover(&current, &legacy)?;
    let mut moved = Store::open(&current, &tmp.path().join("downloads"))?;
    initialize(&mut moved)?;
    let record = &read_json(&marker)?["config"][0];
    assert_eq!(
        record["target"],
        json!(
            current
                .join(".config")
                .join("pdf2zh")
                .join("config.v3.toml")
        )
    );
    let backup = Path::new(record["backup"].as_str().unwrap());
    assert!(backup.starts_with(&current));
    assert_eq!(migrate::restore(&current, backup)?, OLD_CONFIG.as_bytes());
    assert_eq!(glossary(&moved)?.as_array().unwrap().len(), 2);
    assert_eq!(
        read_config(&current.join(CONFIG))?["translation"]["glossaries"],
        json!(local_csv)
    );
    let mut changed = opts.clone();
    changed["settings_snapshot"]["translation"]["qps"] = json!(999);
    let prior = changed.clone();
    assert!(relocate_snapshot(&mut changed, &previous, &current).is_err());
    assert_eq!(changed, prior);
    let original_opts = opts.clone();
    assert!(relocate_snapshot(&mut opts, &previous, &current)?);
    let retry = json!({"options":opts});
    let (_, worker) = task(&moved, &file(), &json!({}), Some(&retry))?;
    let snapshot = Path::new(worker["translation"]["glossaries"].as_str().unwrap());
    assert!(snapshot.starts_with(current.join("work/glossary-snapshots")));
    assert_eq!(worker["translate_engine_settings"]["openai_api_key"], KEY);
    atomic_bytes(snapshot, b"tampered,content")?;
    let mut failed = original_opts.clone();
    assert!(relocate_snapshot(&mut failed, &previous, &current).is_err());
    assert_eq!(failed, original_opts);
    recover(&current, &legacy)?;
    assert!(!previous.exists());
    check_clean(&current)
}

#[test]
fn moving_uploads_does_not_reauthorize_changed_provider_urls() -> Result<()> {
    let tmp = tempdir()?;
    let original = tmp.path().join("home");
    atomic_bytes(&original.join(CONFIG), OLD_CONFIG.as_bytes())?;
    let mut store = start(&tmp)?;
    upload_glossary(&mut store, "words.csv", b"a,b\n")?;
    let channels = store.state["channels"].clone();
    drop(store);
    let next = tmp.path().join("next");
    fs::rename(&original, &next)?;
    let path = next.join(CONFIG);
    let mut cfg = read_config(&path)?;
    cfg["term_openaicompatible_detail"]["term_openai_compatible_base_url"] =
        json!("https://new-gateway.invalid/v1");
    atomic_bytes(&path, &schema::encode(&cfg)?)?;
    recover(&next, &tmp.path().join("legacy"))?;
    let mut moved = Store::open(&next, &tmp.path().join("downloads"))?;
    initialize(&mut moved)?;
    assert_eq!(moved.state["channels"], channels);
    assert_eq!(get(&moved)?["term_api_key_set"], false);
    assert_eq!(glossary(&moved)?.as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn portable_move_leaves_external_glossaries_alone() -> Result<()> {
    let tmp = tempdir()?;
    let home = tmp.path().join("home");
    let local = home.join(".config/pdf2zh/glossaries/manual-Ab12CD/paper.csv");
    atomic_bytes(&local, b"a,b")?;
    for path in [
        "other/manual-Ab12CD/paper.csv",
        ".config/pdf2zh/glossaries/paper.csv",
        ".config/pdf2zh/glossaries/manual-Ab12CD/other.csv",
        ".config/pdf2zh/glossaries/manual-Ab12CD/../manual-Ab12CD/paper.csv",
    ] {
        let original = tmp.path().join("other").join(path);
        let mut cfg = json!({"translation":{"glossaries":original}});
        assert!(!terms::relocate_uploads(&home, &mut cfg)?);
        assert_eq!(cfg["translation"]["glossaries"], json!(original));
    }
    #[cfg(unix)]
    {
        let external = tmp.path().join("other.csv");
        atomic_bytes(&external, b"outside,profile")?;
        let link = local.with_file_name("linked.csv");
        std::os::unix::fs::symlink(&external, &link)?;
        let old = tmp
            .path()
            .join("old/.config/pdf2zh/glossaries/manual-Ab12CD/linked.csv");
        let mut cfg = json!({"translation":{"glossaries":old}});
        assert!(terms::relocate_uploads(&home, &mut cfg).is_err());
        assert_eq!(cfg["translation"]["glossaries"], json!(old));
    }
    Ok(())
}

#[test]
fn existing_plaintext_backup_is_verified_before_removal() -> Result<()> {
    let tmp = tempdir()?;
    let home = tmp.path().join("home");
    let backup = home.join("config/legacy-backup/preexisting/config.v3.toml");
    let marker = home.join("config/migration-v1.json");
    atomic_bytes(&backup, OLD_CONFIG.as_bytes())?;
    atomic_json(
        &marker,
        &json!({"version":1,"config":[{"backup":backup.parent()}]}),
    )?;
    start(&tmp)?;
    assert!(!backup.exists());
    let archive = backup.with_file_name("config.v3.toml.dpapi.json");
    assert_eq!(migrate::restore(&home, &archive)?, OLD_CONFIG.as_bytes());
    let mut value = read_json(&archive)?;
    value["sha256"] = json!("invalid");
    atomic_json(&archive, &value)?;
    atomic_bytes(&backup, OLD_CONFIG.as_bytes())?;
    assert!(start(&tmp).is_err());
    assert_eq!(fs::read_to_string(&backup)?, OLD_CONFIG);
    Ok(())
}

#[cfg(unix)]
#[test]
fn redirected_config_backup_and_term_paths_are_rejected() -> Result<()> {
    use std::os::unix::fs::symlink;
    for relative in [
        ".config",
        "config/legacy-backup",
        "config/migration-v1.json",
        "config/settings-transaction.private.json",
    ] {
        let tmp = tempdir()?;
        let home = tmp.path().join("home");
        let external = tmp.path().join("unrelated");
        fs::create_dir_all(home.join("config"))?;
        fs::create_dir_all(&external)?;
        symlink(&external, home.join(relative))?;
        assert!(start(&tmp).is_err(), "{relative}");
        assert_eq!(fs::read_dir(&external)?.count(), 0);
    }
    let (tmp, mut store) = fresh()?;
    symlink(tmp.path(), store.home.join(".config/pdf2zh/glossaries"))?;
    assert!(upload_glossary(&mut store, "a.csv", b"a,b").is_err());
    Ok(())
}

#[test]
fn csv_upload_delete_freeze_and_retry_detect_changes() -> Result<()> {
    let (_tmp, mut store) = fresh()?;
    let data = "\u{feff}source,target,tgt_lng\n# comment\n\"ABC, test\",\"中文\n第二行\",zh-CN\nKeep,保留,\n";
    for name in [
        "../a.csv",
        "..\\a.csv",
        "C:\\a.csv",
        "bad;csv.csv",
        "data.txt",
        "CON.csv",
    ] {
        assert!(
            upload_glossary(&mut store, name, data.as_bytes()).is_err(),
            "{name}"
        );
    }
    assert!(upload_glossary(&mut store, "bad.csv", b"single-column").is_err());
    assert_eq!(glossary(&store)?, json!([]));
    let rows = upload_glossary(&mut store, "术语.csv", data.as_bytes())?;
    assert_eq!(
        rows[0],
        json!({"file":"术语.csv","source":"ABC, test","target":"中文\n第二行"})
    );
    let rows = upload_glossary(&mut store, "b.csv", b"Keep,retain\nother,else\n")?;
    assert_eq!(rows.as_array().unwrap().len(), 4);
    let (opts, worker) = task(&store, &file(), &json!({}), None)?;
    let frozen = opts["glossary_fingerprints"].as_array().unwrap();
    assert_eq!(frozen.len(), 2);
    let path = Path::new(frozen[0]["path"].as_str().unwrap());
    assert_eq!(
        worker["translation"]["glossaries"],
        opts["settings_snapshot"]["translation"]["glossaries"]
    );
    let staged = path.to_str().unwrap();
    assert!(
        worker["translation"]["glossaries"]
            .as_str()
            .unwrap()
            .starts_with(staged)
    );
    let copy = fs::read(path)?;
    assert!(std::str::from_utf8(&copy)?.contains("tgt_lng"));
    let after = delete_glossary(&mut store, "Keep", Some("b.csv"))?;
    assert_eq!(after.as_array().unwrap().len(), 3);
    delete_glossary(&mut store, "Keep", None)?;
    let final_rows = delete_glossary(&mut store, "ABC, test", None)?;
    assert_eq!(
        final_rows,
        json!([{"file":"b.csv","source":"other","target":"else"}])
    );
    assert_eq!(fs::read(path)?, copy);
    let old = json!({"options":opts});
    assert_eq!(task(&store, &file(), &json!({}), Some(&old))?.1, worker);
    atomic_bytes(path, b"different,modified")?;
    assert!(
        task(&store, &file(), &json!({}), Some(&old))
            .unwrap_err()
            .is::<Conflict>()
    );
    Ok(())
}

#[test]
fn utf16_uploads_preserve_quotes_and_check_utf8_limits_before_rebinding() -> Result<()> {
    for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
        let encode = |text: &str| {
            std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(bytes)
                .collect::<Vec<_>>()
        };
        let (_tmp, mut store) = fresh()?;
        let exact = format!("{}ab", "中".repeat(2730));
        let input = encode(&format!("\"A, B\",\"一📖\n二\"\r\nlarge,{exact}\r\n"));
        let page = upload_glossary_page(&mut store, "two.csv", &input, 0, 2)?;
        assert_eq!(page["rows"][0]["source"], "A, B");
        assert_eq!(page["rows"][0]["target"], "一📖\n二");
        assert_eq!(page["rows"][1]["target"], exact);
        let bad = encode(&format!("oversize,{exact}a\n"));
        assert!(
            upload_glossary(&mut store, "two.csv", &bad)
                .unwrap_err()
                .to_string()
                .contains("8192")
        );
        let mut opposite = input.clone();
        opposite.swap(0, 1);
        let mut malformed = vec![
            opposite,
            input[..input.len() - 1].to_vec(),
            [input.as_slice(), &bytes(0xd800)].concat(),
            [input.as_slice(), &bytes(0xdc00)].concat(),
            [&input[..2], b"plain,bytes\n".as_slice()].concat(),
        ];
        for text in [
            "source,tgt\n",
            "src,target\n",
            "source,target,source\n",
            "a,b\nc,\0d\n",
        ] {
            malformed.push(encode(text));
        }
        for bad in malformed {
            assert!(upload_glossary(&mut store, "two.csv", &bad).is_err());
            assert_eq!(glossary_page(&store, 0, 2)?, page);
        }
        assert_eq!(
            delete_glossary_page(&mut store, "large", None, 0, 2)?["total"],
            1
        );
    }
    Ok(())
}

#[test]
fn utf16_external_glossaries_keep_the_original_bytes_in_task_snapshots() -> Result<()> {
    for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
        let original: Vec<_> = std::iter::once(0xfeff)
            .chain(
                "target,tgt_lng,source\r\n盐,zh-CN,salt\r\nsel,fr,salt\r\nb,,keep\r\n"
                    .encode_utf16(),
            )
            .flat_map(bytes)
            .collect();
        let tmp = tempdir()?;
        let path = tmp.path().join("original.csv");
        atomic_bytes(&path, &original)?;
        atomic_bytes(
            &tmp.path().join("home").join(CONFIG),
            &schema::encode(&json!({"translation":{"glossaries":path}}))?,
        )?;
        let mut store = start(&tmp)?;
        assert_eq!(glossary_page(&store, 0, 3)?["total"], 3);
        let (opts, worker) = task(&store, &file(), &json!({}), None)?;
        let frozen = Path::new(opts["glossary_fingerprints"][0]["path"].as_str().unwrap());
        assert_ne!(frozen, path);
        assert_eq!(fs::read(frozen)?, original);
        let terms = brayer::engine::glossary::Glossary::for_matching(frozen, "zh-CN").unwrap();
        assert_eq!(terms.get_active_entries_for_text("salt")[0].1, "盐");
        let rows = delete_glossary(&mut store, "salt", None)?;
        assert_eq!(
            rows,
            json!([{"source":"keep","target":"b","file":"original.csv"}])
        );
        assert_eq!(fs::read(&path)?, original);
        let old = json!({"options":opts});
        assert_eq!(task(&store, &file(), &json!({}), Some(&old))?.1, worker);
        let mut changed = original;
        changed.swap(0, 1);
        atomic_bytes(frozen, &changed)?;
        assert!(
            task(&store, &file(), &json!({}), Some(&old))
                .unwrap_err()
                .is::<Conflict>()
        );
    }
    Ok(())
}

#[test]
fn deleting_external_glossary_row_never_overwrites_original() -> Result<()> {
    let tmp = tempdir()?;
    let original = tmp.path().join("original.csv");
    atomic_bytes(&original, b"remove,a\nkeep,b")?;
    atomic_bytes(
        &tmp.path().join("home").join(CONFIG),
        &schema::encode(&json!({"translation":{"glossaries":original}}))?,
    )?;
    let mut store = start(&tmp)?;
    let rows = delete_glossary(&mut store, "remove", None)?;
    assert_eq!(
        rows,
        json!([{"source":"keep","target":"b","file":"original.csv"}])
    );
    assert_eq!(fs::read_to_string(&original)?, "remove,a\nkeep,b");
    Ok(())
}

#[tokio::test]
async fn discovery_and_model_test_use_vendor_protocols_and_bounded_responses() -> Result<()> {
    use axum::{Router, body::Body, extract::Request, http::Response};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let host = format!("http://{}", listener.local_addr()?);
    let app=Router::new().fallback(|request:Request|async move {
        let (parts,body)=request.into_parts();
        let bytes=axum::body::to_bytes(body,4096).await.unwrap();
        let data=serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
        let auth=parts.headers.get("Authorization").is_some_and(|h|h=="Bearer fixture-private-value-1");
        let response=Response::builder();
        let payload=match parts.uri.path() {
            "/ok/models" if parts.method=="GET" && auth && bytes.is_empty()=>json!({"data":[{"id":"b"},{"id":"a"},{"id":"a"},{"id":KEY},{"id":"\ninvalid"}]}),
            "/ollama/api/tags" if parts.method=="GET"=>json!({"models":[{"name":"llama"}]}),
            "/qwen/models"=>json!({"data":[{"id":"qwen-plus"},{"id":"qwen-mt-plus"}]}),
            "/ok/chat/completions" if auth && parts.method=="POST" && data["max_completion_tokens"]==256 && data.get("max_tokens").is_none() && data["model"]=="selected" && data["stream"]==false=>json!({"choices":[{"message":{"content":"OK"}}],"usage":{"prompt_tokens":7,"completion_tokens":1}}),
            "/ollama/api/chat" if parts.method=="POST" && data["options"]["num_predict"]==16 && data.get("max_tokens").is_none()=>json!({"message":{"content":"OK"},"prompt_eval_count":7,"eval_count":1}),
            "/qwen/chat/completions" if data["messages"][0]["content"]=="Hello" && data["translation_options"]["target_lang"]=="Chinese"=>json!({"choices":[{"message":{"content":"你好"}}],"usage":{"prompt_tokens":7,"completion_tokens":1}}),
            "/redirect/models"=>return response.status(302).header("Location","/ok/models").body(Body::empty()).unwrap(),
            "/huge/models"=>return response.body(Body::from("x".repeat(512*1024+1))).unwrap(),
            "/denied/models"=>return response.status(401).body(Body::from(KEY)).unwrap(),
            "/missing/chat/completions"=>json!({"choices":[{"message":{"content":"\t "}}]}),
            _=>return response.status(400).body(Body::from(KEY)).unwrap(),
        };
        response.body(Body::from(payload.to_string())).unwrap()
    });
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let draft = |name: &str, route: &str| json!({"service":name,"base_url":format!("{host}/{route}"),"api_key":KEY,"model":"selected"});
    for (service, route, ids) in [
        ("OpenAICompatible", "ok", json!(["a", "b"])),
        ("Ollama", "ollama", json!(["llama"])),
        ("QwenMt", "qwen", json!(["qwen-mt-plus"])),
    ] {
        let (result, event) = probe(&draft(service, route), true).await;
        assert_eq!(result?["models"], ids);
        assert_eq!(event["status"], "ok");
    }
    let (empty, event) = probe(&draft("QwenMt", "ok"), true).await;
    assert!(
        empty
            .unwrap_err()
            .to_string()
            .contains("未返回 Qwen-MT 模型")
    );
    assert_eq!(event["status"], "error");
    for (service, route) in [
        ("OpenAICompatible", "ok"),
        ("Ollama", "ollama"),
        ("QwenMt", "qwen"),
    ] {
        let (result, event) = probe(&draft(service, route), false).await;
        assert!(result?["latency_ms"].is_number());
        assert_eq!(event["input_tokens"], 7);
        assert_eq!(event["output_tokens"], 1);
        assert_eq!(event["status"], "ok");
        assert!(!event.to_string().contains(KEY));
    }
    for (route, models, code) in [
        ("redirect", true, "http_302"),
        ("denied", true, "http_401"),
        ("huge", true, "invalid_response"),
        ("missing", false, "invalid_response"),
    ] {
        let (result, event) = probe(&draft("OpenAICompatible", route), models).await;
        let err = result.unwrap_err().to_string();
        assert!(!err.contains(KEY) && !err.contains(&host));
        assert_eq!(event["status"], "error");
        assert_eq!(event["code"], code);
    }
    server.abort();
    Ok(())
}

#[test]
fn channel_probes_bypass_system_proxy_for_loopback() -> Result<()> {
    // Never mutate proxy variables under other, concurrent Tokio tests.
    let result = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "settings::tests::discovery_and_model_test_use_vendor_protocols_and_bounded_responses",
        ])
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("http_proxy", "http://127.0.0.1:1")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
    Ok(())
}

#[tokio::test]
async fn probes_check_credentials_refusals_token_limits_and_quota() -> Result<()> {
    use axum::{Json, Router, extract::Path as Route, http::StatusCode};
    use std::sync::{Arc, Mutex};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let host = format!("http://{}", listener.local_addr()?);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let responder = move |Route((mode, _)): Route<(String, String)>, Json(data): Json<Value>| {
        log.lock().unwrap().push(mode.clone());
        async move {
            let mut code = StatusCode::OK;
            let mut reply = json!({
                "choices": [{"message": {"content":"OK"}}],
                "usage": {"prompt_tokens":7, "completion_tokens":4}
            });
            match mode.as_str() {
                "legacy" | "billed" if data.get("max_completion_tokens").is_some() => {
                    code = StatusCode::BAD_REQUEST;
                    reply = json!({"error":{
                        "code":"unsupported_parameter", "param":"max_completion_tokens", "message":KEY
                    }});
                    if mode == "billed" {
                        reply["usage"] = json!({"completion_tokens":2});
                    }
                }
                "legacy"
                    if data["max_tokens"] == 16 && data.get("max_completion_tokens").is_none() => {}
                "refusal" => reply["choices"][0]["message"]["refusal"] = json!("No"),
                "think" => {
                    reply["choices"][0]["message"]["content"] = json!("<think>hidden</think>");
                }
                "ollama" => {
                    reply = json!({"message":{"content":"partial"},"done":false,
                        "prompt_eval_count":7,"eval_count":4});
                }
                "length" | "content_filter" | "tool_calls" => {
                    reply["choices"][0]["finish_reason"] = json!(mode);
                }
                "quota" => {
                    code = StatusCode::TOO_MANY_REQUESTS;
                    reply = json!({"error":{"code":"insufficient_quota","message":KEY}});
                }
                "denied" => reply["error"] = json!({"code":"invalid_api_key","message":KEY}),
                _ => code = StatusCode::BAD_REQUEST,
            }
            (code, Json(reply))
        }
    };
    let app = Router::new().route("/{mode}/{*path}", axum::routing::post(responder));
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let draft = |mode: &str| {
        json!({"service":if mode=="ollama" {"Ollama"} else {"OpenAICompatible"},
        "base_url":format!("{host}/{mode}"),"api_key":KEY,"model":"selected"})
    };
    let mut missing = draft("missing");
    missing["api_key"] = json!("  ");
    assert!(
        probe(&missing, false)
            .await
            .0
            .unwrap_err()
            .to_string()
            .contains("密钥")
    );
    assert!(seen.lock().unwrap().is_empty());
    assert!(probe(&draft("legacy"), false).await.0.is_ok());
    assert_eq!(*seen.lock().unwrap(), ["legacy", "legacy"]);
    for mode in [
        "refusal",
        "think",
        "ollama",
        "length",
        "content_filter",
        "tool_calls",
    ] {
        let (result, event) = probe(&draft(mode), false).await;
        assert!(result.is_err(), "{mode}");
        assert_eq!(event["code"], "invalid_response");
        assert_eq!(event["input_tokens"], 7);
        assert_eq!(event["output_tokens"], 4);
    }
    for (mode, code) in [
        ("denied", "http_401"),
        ("quota", "http_402"),
        ("billed", "http_400"),
        ("other", "http_400"),
    ] {
        let (result, event) = probe(&draft(mode), false).await;
        assert!(!result.unwrap_err().to_string().contains(KEY));
        assert_eq!(event["code"], code);
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .filter(|s| s.as_str() == mode)
                .count(),
            1
        );
    }
    server.abort();
    Ok(())
}

#[test]
fn python_cli_defaults_and_snapshot_fixture_are_compatible() -> Result<()> {
    // Python 800c09e, desktop.storage.fingerprint(CLIEnvSettingsModel().model_dump(mode="json")).
    assert_eq!(
        crate::files::fingerprint(&defaults()),
        "beef01089768c1eb18920312d86d2f32bf398b7de93176244ce018ac4b3d51f2"
    );
    let tmp = tempdir()?;
    atomic_bytes(&tmp.path().join("home").join(CONFIG), OLD_CONFIG.as_bytes())?;
    let store = start(&tmp)?;
    // The snapshot and credential paths were produced by desktop.snapshots.freeze.
    let mut fixture: Value = serde_json::from_str(include_str!("fixtures/python-snapshot.json"))?;
    fixture["channel_id"] = channels(&store)["active_id"].clone();
    let (_, worker) = task(
        &store,
        &file(),
        &json!({}),
        Some(&json!({"options":fixture})),
    )?;
    assert_eq!(
        worker["translate_engine_settings"]["openai_model"],
        "旧模型"
    );
    assert_eq!(worker["translate_engine_settings"]["openai_api_key"], KEY);
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_api_key"],
        KEY2
    );
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_model"],
        "term-2024"
    );
    assert_eq!(worker["pdf"]["pages"], "1-5");
    assert_eq!(
        worker["translation"]["custom_system_prompt"],
        "旧版提示“只翻译句子”。"
    );
    Ok(())
}

#[test]
fn previously_unrecognized_legacy_channel_keys_are_upgraded() -> Result<()> {
    let tmp = tempdir()?;
    let home = tmp.path().join("home");
    recover(&home, &tmp.path().join("legacy"))?;
    let mut store = Store::open(&home, &tmp.path().join("downloads"))?;
    let mut cfg = json!({"dify":true,"dify_detail":{"dify_url":"https://dify.invalid/api","dify_apikey":KEY},
        "deepl_detail":{"deepl_auth_key":KEY2},
        "tencentmechinetranslation_detail":{"tencentcloud_secret_id":"id","tencentcloud_secret_key":"fixture-private-value-3"}});
    let secret = vault::seal(
        &home,
        &serde_json::to_string(&vault::scrub(&mut cfg, false))?,
    )?;
    atomic_bytes(&home.join(CONFIG), &schema::encode(&cfg)?)?;
    let rows=["Dify","DeepL","TencentMechineTranslation"].iter().map(|&name|json!({
        "id":name,"service":name,"base_url":"","model":"","name":name,"secret":"","revision":1,
    })).collect::<Vec<_>>();
    store.state["channels"] = json!({"active_id":"Dify","profiles":rows,"legacy_secrets":secret});
    store.persist()?;
    let mut store = start(&tmp)?;
    let (_, worker) = task(&store, &file(), &json!({}), None)?;
    assert_eq!(worker["translate_engine_settings"]["dify_apikey"], KEY);
    assert_eq!(
        worker["translate_engine_settings"]["dify_url"],
        "https://dify.invalid/api"
    );
    activate(&mut store, "DeepL")?;
    assert_eq!(
        active_config(&home)?["deepl_detail"]["deepl_auth_key"],
        KEY2
    );
    activate(&mut store, "TencentMechineTranslation")?;
    let (_, worker) = task(&store, &file(), &json!({}), None)?;
    assert_eq!(
        worker["translate_engine_settings"]["tencentcloud_secret_id"],
        "id"
    );
    assert_eq!(
        worker["translate_engine_settings"]["tencentcloud_secret_key"],
        "fixture-private-value-3"
    );
    check_clean(&home)
}

#[test]
fn changing_the_term_endpoint_does_not_forward_existing_keys() -> Result<()> {
    let tmp = tempdir()?;
    atomic_bytes(&tmp.path().join("home").join(CONFIG), OLD_CONFIG.as_bytes())?;
    let store = start(&tmp)?;
    let mut cfg = config(&store)?;
    cfg["term_openaicompatible_detail"]["term_openai_compatible_base_url"] =
        json!("https://other.invalid/v1");
    atomic_bytes(&store.home.join(CONFIG), &schema::encode(&cfg)?)?;
    let current = active_config(&store.home)?;
    assert_eq!(
        current["term_openaicompatible_detail"]["term_openai_compatible_api_key"],
        ""
    );
    assert!(task(&store, &file(), &json!({}), None).is_err());
    Ok(())
}

#[test]
fn web_session_overrides_stay_out_of_persistent_history() -> Result<()> {
    for disabled in [true, false] {
        let (tmp, mut store) = fresh()?;
        let original = store.state.clone();
        let disk = fs::read(store.home.join(CONFIG))?;
        let mut conf = schema::parse(OLD_CONFIG.as_bytes())?;
        conf["gui_settings"] = json!({"disable_config_auto_save":disabled,"server_port":0});
        conf["translation"]["qps"] = json!(8);
        conf["clitranslator_detail"]["clitranslator_command"] =
            json!("ignored fixture-private-value-command");
        session(&mut store, &conf)?;
        assert_eq!(get(&store)?["service"], "OpenAI");
        assert_eq!(get(&store)?["requested_qps"], 8);
        assert_eq!(store.state, original);
        let updated = put(
            &mut store,
            &json!({"qps":4,"model":"web-model","api_key":"fixture-private-value-new"}),
        )?;
        assert_eq!(updated["model"], "web-model");
        let (options, worker) = task(&store, &file(), &json!({}), None)?;
        assert_eq!(
            worker["translate_engine_settings"]["openai_api_key"],
            "fixture-private-value-new"
        );
        assert_eq!(
            worker["term_extraction_engine_settings"]["openai_compatible_api_key"],
            KEY2
        );
        assert!(!options.to_string().contains("fixture-private-value"));
        if disabled {
            assert_eq!(store.state, original);
            assert_eq!(fs::read(store.home.join(CONFIG))?, disk);
            assert_eq!(get(&start(&tmp)?)?["service"], "SiliconFlowFree");
        } else {
            let restarted = start(&tmp)?;
            assert_eq!(get(&restarted)?["model"], "web-model");
            assert_eq!(
                active_config(&restarted.home)?["openai_detail"]["openai_api_key"],
                "fixture-private-value-new"
            );
        }
        check_clean(&store.home)?;
    }
    Ok(())
}

#[test]
fn page_and_cache_switches_can_be_saved_or_overridden_per_task() -> Result<()> {
    let (tmp, mut store) = fresh()?;
    let mut payload = json!({});
    let mut originals = json!({});
    task_fields(&defaults(), &mut originals);
    for (_, key) in SWITCHES {
        payload[key] = json!(originals[key] != true);
    }
    // Automatic OCR overrides both manual OCR flags in the worker.
    payload["auto_enable_ocr_workaround"] = json!(false);
    let saved = put(&mut store, &payload)?;
    for (_, key) in SWITCHES {
        assert_eq!(saved[key], payload[key]);
    }
    let mut store = start(&tmp)?;
    let (opts, worker) = task(&store, &file(), &originals, None)?;
    let (other, other_worker) = task(&store, &file(), &json!({}), None)?;
    for (section, key) in SWITCHES {
        assert_eq!(opts[key], originals[key]);
        assert_eq!(worker[section][key], originals[key]);
        assert_eq!(other[key], payload[key]);
        assert_eq!(other_worker[section][key], payload[key]);
    }
    assert!(put(&mut store, &json!({"ignore_cache":"no"})).is_err());
    Ok(())
}

#[test]
fn script_and_region_tags_keep_their_locale_in_output_names() -> Result<()> {
    for (locale, expected) in [
        ("zh-Hant-TW", "zh-Hant-TW"),
        ("zh-Hant-HK", "zh-Hant-HK"),
        ("zh-Hans-CN", "zh-Hans-CN"),
        ("sr-Latn-RS", "sr-Latn-RS"),
        ("zh_Hant_HK", "zh-Hant-HK"),
    ] {
        let cfg = json!({"google":true,"translation":{"lang_in":locale,"lang_out":locale}});
        let parsed = model(&cfg)?;
        assert_eq!(parsed["translation"]["lang_in"], expected);
        assert_eq!(parsed["translation"]["lang_out"], expected);
    }
    for locale in [
        "zh-Hant-../TW",
        r"zh-Hant-\TW",
        "zh-Hant-TW:ads",
        "sr-Latn-.RS",
        "sr-La-RS",
        "zh-Hant-HK-x",
        "en-US.exe",
        "zh-Hant-中",
        "zh-Hant-TW\0",
    ] {
        let cfg = json!({"google":true,"translation":{"lang_out":locale}});
        assert!(model(&cfg).is_err(), "{locale:?}");
    }
    Ok(())
}

#[test]
fn legacy_zero_page_count_means_no_explicit_split() -> Result<()> {
    for literal in ["0", "'0'"] {
        let toml = format!("google=true\n[pdf]\nmax_pages_per_part={literal}\n");
        let cfg = schema::parse(toml.as_bytes())?;
        assert!(model(&cfg)?["pdf"]["max_pages_per_part"].is_null());
    }
    for count in [1, 49, 50, 100] {
        let cfg = json!({"google":true,"pdf":{"max_pages_per_part":count}});
        assert_eq!(model(&cfg)?["pdf"]["max_pages_per_part"], count);
    }
    assert!(model(&json!({"google":true,"pdf":{"max_pages_per_part":-1}})).is_err());
    Ok(())
}

#[test]
fn advanced_translation_and_pdf_options_are_typed_and_validated() -> Result<()> {
    let (_tmp, mut store) = fresh()?;
    let changes = json!({"min_text_length":0,"term_qps":3,"term_pool_max_workers":0,"max_pages_per_part":15,
        "split_short_lines":true,"short_line_split_factor":0.35,"non_formula_line_iou_threshold":0.7,
        "figure_table_protection_threshold":0.8,"formular_font_pattern":"Math|CMR","formular_char_pattern":"[𝛼-𝜔]"});
    let settings = put(&mut store, &changes)?;
    let (options, worker) = task(&store, &file(), &json!({}), None)?;
    for (section, name) in EXTRA_FIELDS {
        assert_eq!(settings[name], changes[name]);
        assert_eq!(worker[section][name], changes[name]);
        assert_eq!(options[name], changes[name]);
    }
    for invalid in [
        json!({"short_line_split_factor":0.02}),
        json!({"term_qps":0}),
        json!({"term_pool_max_workers":-2}),
        json!({"formular_char_pattern":"["}),
        json!({"max_pages_per_part":0}),
        json!({"figure_table_protection_threshold":2}),
        json!({"non_formula_line_iou_threshold":-1.0}),
        json!({"min_text_length":true}),
        json!({"skip_formula_offset_calculation":0}),
    ] {
        assert!(put(&mut store, &invalid).is_err(), "{invalid}");
        assert!(task(&store, &file(), &invalid, None).is_err(), "{invalid}");
    }
    let (_, changed) = task(
        &store,
        &file(),
        &json!({"auto_enable_ocr_workaround":true,"ocr_workaround":true,
        "skip_scanned_detection":true,"enhance_compatibility":true,"formular_font_pattern":""}),
        None,
    )?;
    for field in ["skip_scanned_detection", "ocr_workaround"] {
        assert_eq!(changed["pdf"][field], false);
    }
    for field in ["skip_clean", "disable_rich_text_translate"] {
        assert_eq!(changed["pdf"][field], true);
    }
    assert!(changed["pdf"]["formular_font_pattern"].is_null());
    Ok(())
}

#[test]
fn formula_overrides_survive_snapshots_and_reject_excessive_or_bad_patterns() -> Result<()> {
    let (_tmp, mut store) = fresh()?;
    let rules = json!({
        "formular_font_pattern": r"(?i)^(?!.*text)(?P<face>[a-z]+)-(?P=face)$",
        "formular_char_pattern": r"(?<!A)@(?!B)",
    });
    put(&mut store, &rules)?;
    let (opts, worker) = task(&store, &file(), &json!({}), None)?;
    for key in ["formular_font_pattern", "formular_char_pattern"] {
        assert_eq!(opts[key], rules[key]);
        assert_eq!(worker["pdf"][key], rules[key]);
    }
    for invalid in [r"(?<=a+)b", r"(?<=a|bc)d", r"(a)\9", r"(?=x{10000000})"] {
        let update = json!({"formular_font_pattern": invalid});
        assert!(put(&mut store, &update).is_err());
        assert!(task(&store, &file(), &update, None).is_err());
    }
    let original = json!({"options": opts});
    assert_eq!(
        task(&store, &file(), &json!({}), Some(&original))?.1,
        worker
    );
    Ok(())
}

#[test]
fn dedicated_term_profile_is_bound_to_its_origin_and_uses_safe_options() -> Result<()> {
    let (tmp, mut store) = fresh()?;
    let saved = put(
        &mut store,
        &json!({
            "channel":{"name":"Main","service":"OpenAI","api_key":KEY,"model":"translate"},
            "provider_options":{"openai_temperature":"0.4","openai_send_temprature":true},
            "term_service":"OpenAICompatible","term_api_key":KEY2,
            "term_base_url":"https://term.invalid/v1","term_model":"terms",
            "term_provider_options":{"openai_compatible_enable_json_mode":true},
        }),
    )?;
    assert_eq!(saved["term_api_key_set"], true);
    assert_eq!(saved["term_model"], "terms");
    assert_eq!(saved["term_services"].as_array().unwrap().len(), 14);
    assert_eq!(
        saved["channel_guides"]["OpenAI"]["types"]["openai_send_temprature"],
        "bool"
    );
    assert_eq!(
        saved["channel_guides"]["OpenAI"]["defaultModel"],
        "gpt-4o-mini"
    );
    assert!(!saved.to_string().contains(KEY2));
    let mut store = start(&tmp)?;
    let saved = get(&store)?;
    assert_eq!(saved["term_service"], "OpenAICompatible");
    let (opts, worker) = task(&store, &file(), &json!({}), None)?;
    assert!(!opts.to_string().contains(KEY2));
    assert_eq!(
        worker["translate_engine_settings"]["openai_temperature"],
        "0.4"
    );
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_enable_json_mode"],
        true
    );
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_api_key"],
        KEY2
    );
    for invalid in [
        json!({"term_base_url":"https://changed.invalid"}),
        json!({"term_service":"DeepSeek"}),
        json!({"term_service":"Bing","term_api_key":""}),
        json!({"provider_options":{"openai_api_key":"redirect"}}),
        json!({"provider_options":{"openai_base_url":"https://redirect.invalid"}}),
        json!({"provider_options":{"openai_send_temprature":"true"}}),
        json!({"term_provider_options":{"term_openai_compatible_timeout":"10"}}),
        json!({"provider_options":{"clitranslator_command":"malicious command"}}),
    ] {
        assert!(put(&mut store, &invalid).is_err(), "{invalid}");
    }
    put(
        &mut store,
        &json!({"term_api_key":"term-new","term_model":"terms-new"}),
    )?;
    let old = json!({"options":opts});
    let (_, worker) = task(&store, &file(), &json!({}), Some(&old))?;
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_api_key"],
        "term-new"
    );
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_model"],
        "terms"
    );
    let automatic = put(&mut store, &json!({"term_service":"","term_api_key":""}))?;
    assert_eq!(automatic["term_service"], "");
    assert_eq!(automatic["term_api_key_set"], false);
    let mut store = start(&tmp)?;
    assert_eq!(get(&store)?["term_service"], "");
    // Returning to the same provider must not silently revive the deleted key.
    assert!(put(&mut store, &json!({"term_service":"OpenAICompatible"})).is_err());
    assert!(
        task(&store, &file(), &json!({}), None)?.1["term_extraction_engine_settings"].is_null()
    );
    check_clean(&store.home)
}

#[test]
fn glossary_pages_stream_across_files_after_mutations() -> Result<()> {
    let (_tmp, mut store) = fresh()?;
    let csv = "\u{feff}source,target\n# comment\nA,1\n\"B,2\",2\nC,3\n";
    let first = upload_glossary_page(&mut store, "one.csv", csv.as_bytes(), 1, 1)?;
    assert_eq!(
        first,
        json!({"rows":[{"source":"B,2","target":"2","file":"one.csv"}],"total":3})
    );
    let second = upload_glossary_page(&mut store, "two.csv", b"D,4\nE,5\n", 2, 2)?;
    assert_eq!(second["rows"][0]["source"], "C");
    assert_eq!(second["rows"][1]["source"], "D");
    assert_eq!(second["total"], 5);
    assert_eq!(
        glossary_page(&store, usize::MAX, 1)?,
        json!({"rows":[],"total":5})
    );
    let deleted = delete_glossary_page(&mut store, "B,2", Some("one.csv"), 2, 1)?;
    assert_eq!(
        deleted,
        json!({"rows":[{"source":"D","target":"4","file":"two.csv"}],"total":4})
    );
    assert_eq!(glossary_page(&store, 0, 100)?["rows"], glossary(&store)?);
    Ok(())
}

#[test]
fn glossary_stream_matches_legacy_array_and_failed_output_rolls_back() -> Result<()> {
    use std::io;
    struct FailingOutput {
        fail_on_flush: bool,
    }
    impl io::Write for FailingOutput {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.fail_on_flush {
                Ok(bytes.len())
            } else {
                Err(io::ErrorKind::ConnectionAborted.into())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("injected flush failure"))
        }
    }
    let (_tmp, mut store) = fresh()?;
    let mut output = Vec::new();
    glossary_stream(&store, &mut output)?;
    assert_eq!(output, b"[]");
    output.clear();
    let csv = "source,target\nA,甲\nB,\"乙\n含逗号,和\"\"引号\"\"\"\n";
    upload_glossary_stream(&mut store, "术语.csv", csv.as_bytes(), &mut output)?;
    let expected = glossary(&store)?;
    assert_eq!(expected.as_array().unwrap().len(), 2);
    assert_eq!(serde_json::from_slice::<Value>(&output)?, expected);
    let before = fs::read(store.home.join(CONFIG))?;
    let directory = store.home.join(".config/pdf2zh/glossaries");
    for fail_on_flush in [false, true] {
        let mut failure = FailingOutput { fail_on_flush };
        for err in [
            upload_glossary_stream(&mut store, "术语.csv", b"new,record", &mut failure)
                .unwrap_err(),
            delete_glossary_stream(&mut store, "B", None, &mut failure).unwrap_err(),
        ] {
            let kind = err.downcast_ref::<io::Error>().unwrap().kind();
            assert_eq!(
                kind,
                if fail_on_flush {
                    io::ErrorKind::Other
                } else {
                    io::ErrorKind::ConnectionAborted
                }
            );
        }
        assert_eq!(fs::read(store.home.join(CONFIG))?, before);
        assert_eq!(fs::read_dir(&directory)?.count(), 1);
        assert_eq!(glossary(&store)?, expected);
    }
    output.clear();
    delete_glossary_stream(&mut store, "B", Some("术语.csv"), &mut output)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&output)?,
        json!([
            {"file":"术语.csv","source":"A","target":"甲"}
        ])
    );
    let mut read = Vec::new();
    glossary_stream(&store, &mut read)?;
    assert_eq!(read, output);
    Ok(())
}

#[test]
fn new_glossary_limits_measure_utf8_fields_and_keep_existing_long_entries() -> Result<()> {
    let tmp = tempdir()?;
    let original = tmp.path().join("old.csv");
    let exact = "x".repeat(8192);
    let large = "字".repeat(2731);
    let raw = format!("remove,short\n{large},keep\n");
    atomic_bytes(&original, raw.as_bytes())?;
    atomic_bytes(
        &tmp.path().join("home").join(CONFIG),
        &schema::encode(&json!({"translation":{"glossaries":original}}))?,
    )?;
    let mut store = start(&tmp)?;
    let mut output = Vec::new();
    delete_glossary_stream(&mut store, "remove", None, &mut output)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&output)?[0]["source"],
        large
    );
    assert_eq!(fs::read_to_string(&original)?, raw);
    let csv = format!("metadata,target,source\n{large},{exact},ok\n");
    upload_glossary_page(&mut store, "new.csv", csv.as_bytes(), 0, 2)?;
    for pair in [format!("a,{large}"), format!("{large},b")] {
        let input = format!("target,source\nok,short\n{pair}\n");
        let err = upload_glossary_stream(&mut store, "new.csv", input.as_bytes(), &mut output)
            .unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains("第 3 行") && message.contains("8192"),
            "{message}"
        );
    }
    assert_eq!(glossary_page(&store, 1, 1)?["rows"][0]["target"], exact);
    Ok(())
}

#[test]
fn glossary_search_counts_only_matches_across_files_and_preserves_literals() -> Result<()> {
    let (_tmp, mut store) = fresh()?;
    let data = "source,target\n# comment\nÉnergie,能量\n温度,ÉNERGIE\nΩ,电阻\n";
    upload_glossary_page(&mut store, "main.csv", data.as_bytes(), 0, 1)?;
    let symbols = [".", "..", "?", "#", "#tag", "/", "\\", "(.*)"];
    let mut csv = String::from("source,target\n");
    for symbol in symbols {
        csv.push_str(&format!("{symbol},符号\n"));
    }
    upload_glossary_page(&mut store, "ÉNERGIE.csv", csv.as_bytes(), 0, 1)?;
    assert_eq!(
        glossary_search_page(&store, 0, 3, "")?,
        glossary_page(&store, 0, 3)?
    );
    let page = glossary_search_page(&store, 1, 2, "éNeRg")?;
    assert_eq!(page["total"], 10);
    assert_eq!(page["rows"][0]["source"], "温度");
    assert_eq!(page["rows"][1]["source"], ".");
    assert_eq!(glossary_search_page(&store, 0, 3, "ω")?["total"], 1);
    assert_eq!(glossary_search_page(&store, 0, 3, "(.*)")?["total"], 1);
    assert_eq!(
        glossary_search_page(&store, 0, 3, "absent")?,
        json!({"total":0,"rows":[]})
    );
    for (i, symbol) in symbols.iter().enumerate() {
        let page = delete_glossary_page(&mut store, symbol, Some("ÉNERGIE.csv"), 0, 1)?;
        assert_eq!(page["total"], 3 + symbols.len() - i - 1);
    }
    Ok(())
}

#[test]
fn api_models_apply_main_and_term_defaults_and_validate_engine_claims() -> Result<()> {
    let mut m = json!({"translate_engine_settings":{"translate_engine_type":"Google","support_llm":"yes"},
        "term_extraction_engine_settings":{"translate_engine_type":"OpenAI","openai_api_key":KEY},
        "translation":{"qps":7},"openai":true});
    validate_model(&mut m)?;
    assert_eq!(
        m["translate_engine_settings"],
        json!({"translate_engine_type":"Google"})
    );
    assert_eq!(m["translation"]["qps"], 7);
    assert_eq!(m["term_extraction_engine_settings"]["openai_api_key"], KEY);
    assert_eq!(
        m["term_extraction_engine_settings"]["openai_model"],
        "gpt-4o-mini"
    );
    assert_eq!(m["pdf"]["watermark_output_mode"], "watermarked");
    assert!(m.get("openai").is_none());
    let mut copy = m.clone();
    validate_model(&mut copy)?;
    assert_eq!(copy, m);
    m["term_extraction_engine_settings"] =
        json!({"translate_engine_type":"Google","support_llm":"yes"});
    assert!(validate_model(&mut m).is_err());
    assert!(validate_model(&mut json!({})).is_err());
    Ok(())
}

#[test]
fn explicit_web_file_has_isolated_encrypted_atomic_writeback() -> Result<()> {
    let (tmp, mut store) = fresh()?;
    let path = tmp.path().join("profile.toml");
    let disk = fs::read(store.home.join(CONFIG))?;
    let state = store.state.clone();
    fs::write(&path, OLD_CONFIG)?;
    let mut source = read_custom(&store.home, &path)?;
    source["config_file"] = json!(path);
    source["gui_settings"]["auth_file"] = json!("/path/from-command-line");
    source["clitranslator_detail"]["clitranslator_command"] = json!("transient command");
    session(&mut store, &source)?;
    assert_eq!(fs::read_to_string(&path)?, OLD_CONFIG);
    put(
        &mut store,
        &json!({"qps":6,"api_key":"fixture-private-value-4"}),
    )?;
    put(&mut store, &json!({"model":"selected-model"}))?;
    assert_eq!(store.state, state);
    assert_eq!(fs::read(store.home.join(CONFIG))?, disk);
    let saved = fs::read_to_string(&path)?;
    for value in [
        "fixture-private-value",
        "/path/from-command-line",
        "transient command",
    ] {
        assert!(!saved.contains(value));
    }
    let archived = store.home.join("config/legacy-backup").join(format!(
        "cli-{}.json",
        crate::files::digest(OLD_CONFIG.as_bytes())
    ));
    assert_eq!(
        migrate::restore(&store.home, &archived)?,
        OLD_CONFIG.as_bytes()
    );
    #[cfg(unix)]
    for file in [&path, &archived] {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(file.metadata()?.mode() & 0o077, 0);
    }
    let reread = read_custom(&store.home, &path)?;
    assert!(reread["gui_settings"].get("ui_lang").is_none());
    assert_eq!(
        reread["extension"]["secret_token"],
        "fixture-private-value-3"
    );
    let worker = model(&reread)?;
    assert_eq!(worker["translation"]["qps"], 6);
    assert_eq!(
        worker["translate_engine_settings"]["openai_model"],
        "selected-model"
    );
    assert_eq!(
        worker["translate_engine_settings"]["openai_api_key"],
        "fixture-private-value-4"
    );
    assert_eq!(
        worker["term_extraction_engine_settings"]["openai_compatible_api_key"],
        KEY2
    );
    let changed = saved.replace("https://test.invalid", "https://else.invalid");
    fs::write(&path, &changed)?;
    assert!(model(&read_custom(&store.home, &path)?).is_err());
    let error = put(&mut store, &json!({"qps":10})).unwrap_err();
    assert!(error.is::<Conflict>());
    assert_eq!(fs::read_to_string(&path)?, changed);
    assert_eq!(get(&store)?["qps"], 6);
    check_clean(&store.home)
}

#[test]
fn original_gradio_language_names_can_be_used_in_toml_and_cli() -> Result<()> {
    let language_names: std::collections::HashMap<String, String> =
        serde_json::from_str(include_str!("languages.json"))?;
    assert_eq!(language_names.len(), 153);
    for (name, code) in language_names {
        assert_eq!(normalize_lang(&name.to_uppercase()), code);
    }
    let model = model(
        &json!({"translation":{"lang_in":"Brazilian Portuguese","lang_out":"Filipino (Tagalog)"}}),
    )?;
    assert_eq!(model["translation"]["lang_in"], "pt-BR");
    assert_eq!(model["translation"]["lang_out"], "tl");
    Ok(())
}

#[test]
fn layout_url_is_local_settings_only_and_retry_needs_current_authorization() -> Result<()> {
    let (tmp, mut store) = fresh()?;
    let url = "https://layout.invalid/api";
    let empty = json!({});
    let local = json!({"options":task(&store, &file(), &empty, None)?.0});
    let input = json!({"rpc_doclayout":format!(" {url} ")});
    assert!(task(&store, &file(), &input, None).is_err());
    let saved = put(&mut store, &input)?;
    assert_eq!(saved["rpc_doclayout"], url);
    assert_eq!(saved["rpc_doclayout_enabled"], true);
    assert_eq!(saved["rpc_doclayout_invalid"], false);
    drop(store);
    let mut store = start(&tmp)?;
    assert_eq!(get(&store)?["rpc_doclayout"], url);
    let (options, worker) = task(&store, &file(), &empty, None)?;
    assert_eq!(worker["translation"]["rpc_doclayout"], url);
    assert_eq!(
        options["settings_snapshot"]["translation"]["rpc_doclayout"],
        url
    );
    let remote = json!({"options":options});
    let (_, retry) = task(&store, &file(), &empty, Some(&remote))?;
    assert_eq!(retry["translation"]["rpc_doclayout"], url);
    let (_, retry) = task(&store, &file(), &empty, Some(&local))?;
    assert!(retry["translation"]["rpc_doclayout"].is_null());
    for bad in [
        json!(true),
        json!("http://user:secret@layout.invalid"),
        json!("https://layout.invalid?key=secret"),
        json!("file:///secret"),
    ] {
        let err = put(&mut store, &json!({"rpc_doclayout":bad})).unwrap_err();
        assert!(!err.to_string().contains("secret"));
        assert_eq!(get(&store)?["rpc_doclayout"], url);
    }
    for address in [json!("https://other.invalid"), json!("  "), Value::Null] {
        put(&mut store, &json!({"rpc_doclayout":address}))?;
        let err = task(&store, &file(), &empty, Some(&remote)).unwrap_err();
        assert!(err.is::<Conflict>() && !err.to_string().contains("layout.invalid"));
    }
    assert!(task(&store, &file(), &empty, None)?.1["translation"]["rpc_doclayout"].is_null());
    assert!(read_config(&store.home.join(CONFIG))?["translation"]["rpc_doclayout"].is_null());
    Ok(())
}

#[test]
fn unsafe_legacy_layout_endpoint_is_hidden_but_removable() -> Result<()> {
    let tmp = tempdir()?;
    let bad = "https://user:secret@layout.invalid";
    atomic_bytes(
        &tmp.path().join("home").join(CONFIG),
        format!("[translation]\nrpc_doclayout = '{bad}'\n").as_bytes(),
    )?;
    let mut store = start(&tmp)?;
    let old = get(&store)?;
    assert_eq!(old["rpc_doclayout_invalid"], true);
    assert_eq!(old["rpc_doclayout_enabled"], false);
    assert_eq!(old["rpc_doclayout"], "");
    assert!(!old.to_string().contains(bad));
    let mut snapshot = json!({"translation":{"rpc_doclayout":bad}});
    redact_snapshot(&mut snapshot);
    assert!(snapshot["translation"]["rpc_doclayout"].is_null());
    assert!(task(&store, &file(), &json!({}), None).is_err());
    let cleared = put(&mut store, &json!({"rpc_doclayout":""}))?;
    assert_eq!(cleared["rpc_doclayout_invalid"], false);
    assert!(task(&store, &file(), &json!({}), None)?.1["translation"]["rpc_doclayout"].is_null());
    Ok(())
}

#[test]
fn launcher_paths_are_not_persisted_and_layout_urls_require_safe_origins() -> Result<()> {
    let (_tmp, mut store) = fresh()?;
    session(
        &mut store,
        &json!({"gui_settings":{"disable_config_auto_save":true,"auth_file":"/private/login.csv",
        "welcome_page":"/private/welcome.html"},"basic":{"input_files":["/private/old.pdf"]}}),
    )?;
    let (options, worker) = task(&store, &file(), &json!({}), None)?;
    assert!(!options.to_string().contains("/private/"));
    assert!(!worker.to_string().contains("/private/"));
    for endpoint in [
        "file:///etc/passwd",
        "http://user:secret@example.invalid",
        "https://example.invalid?key=secret",
        "https://example.invalid;custom",
        "https://example.invalid#secret",
    ] {
        let error = model(&json!({"translation":{"rpc_doclayout":endpoint}})).unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }
    let valid = "http://127.0.0.1:8080/api";
    assert_eq!(
        model(&json!({"translation":{"rpc_doclayout":valid}}))?["translation"]["rpc_doclayout"],
        valid
    );
    Ok(())
}
