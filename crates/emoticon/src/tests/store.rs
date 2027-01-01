use std::assert_matches;
use std::fs;
use std::io;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chatbot_state::testsupport::TempState;

use crate::fixture::{
    JPEG, Pack, Recorder, decode_hex, jpeg, sample_manifest, sample_pack, sample_store,
    sync_fixture_pack, sync_manifest,
};
use crate::root::PackRoot;
use crate::store::Picker;
use crate::{
    DEFAULT_RATE_LIMIT, Error, MAX_MANIFEST_BYTES, PreparedPack, Settings, Store, SyncStatus,
    sync_pack,
};

async fn select(store: &Store, room: &str, query: &str) -> Result<String, Error> {
    let selection = store.prepare("packcon", query).await?;
    store
        .select(&selection, room)
        .await
        .map(|image| image.file.to_string())
}

async fn catalog(store: &Store) -> Result<Arc<str>, Error> {
    store
        .rendered_catalog("packcon", DEFAULT_RATE_LIMIT.get())
        .await
}

async fn warm(store: &Store) -> Result<usize, Error> {
    store
        .warm(
            "packcon",
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(30),
        )
        .await
}

fn entries(store: &Store) -> usize {
    store.stats().entries
}

#[tokio::test]
async fn selection_avoids_repeating_the_previous_image_in_a_room() {
    let (state, store) = sample_store(Settings::default()).await;
    let first = select(&store, "room", "썰스").await.expect("first");
    for _ in 0..20 {
        let next = select(&store, "room", "썰스").await.expect("next");
        assert_ne!(next, first);
        let back = select(&store, "room", "썰스").await.expect("back");
        assert_eq!(back, first);
    }
    assert_eq!(select(&store, "other", "썰스").await, Ok(first));
    assert_eq!(
        select(&store, "room", "죽어").await,
        Ok("images/004.jpg".to_owned())
    );
    assert_eq!(
        select(&store, "room", " VB ").await,
        Ok("images/003.jpg".to_owned())
    );
    assert_eq!(
        select(&store, "room", "욕").await,
        Ok("images/001.jpg".to_owned())
    );
    state.close().await;
}

fn manifest(files: &[u8]) -> String {
    let items: Vec<_> = files
        .iter()
        .map(|file| {
            serde_json::json!({
                "key": "tag", "category": "group", "file": format!("images/00{file}.jpg")
            })
        })
        .collect();
    serde_json::json!({
        "version": 1, "pack": "packcon", "command": "팩콘",
        "categories": [{"name": "group", "aliases": ["alias"]}], "items": items
    })
    .to_string()
}

#[tokio::test]
async fn a_missing_previous_path_and_an_invalid_filtered_rank_choose_the_first_entry() {
    let (state, store) = sample_store(Settings::default()).await;
    sync_manifest(&state.db, &manifest(&[1, 2, 3])).await;
    let store = store.with_picker(|len| if len == 3 { 0 } else { len });
    for room in ["removed", "overflow"] {
        assert_eq!(
            select(&store, room, "tag").await.as_deref(),
            Ok("images/001.jpg")
        );
    }
    sync_manifest(&state.db, &manifest(&[2, 3])).await;
    assert_eq!(
        select(&store, "removed", "tag").await.as_deref(),
        Ok("images/002.jpg")
    );
    sync_manifest(&state.db, &manifest(&[3, 1, 1, 2])).await;
    let store = store.with_picker(|_| usize::MAX);
    assert_eq!(
        select(&store, "overflow", "tag").await.as_deref(),
        Ok("images/003.jpg")
    );
    state.close().await;
}

#[tokio::test]
async fn every_eligible_rank_matches_manifest_order_including_duplicate_files() {
    let (state, mut store) = sample_store(Settings::default()).await;
    let files = [1, 2, 1, 3, 1, 4, 4, 2];
    let ranks: [Picker; 8] = [|_| 0, |_| 1, |_| 2, |_| 3, |_| 4, |_| 5, |_| 6, |_| 7];
    sync_manifest(&state.db, &manifest(&files)).await;
    let selection = store.prepare("packcon", "group").await.expect("selection");
    for (i, last) in files.iter().enumerate() {
        for (rank, file) in files.iter().filter(|file| *file != last).enumerate() {
            let room = format!("{i}-{rank}");
            store = store.with_picker(ranks[i]);
            let first = store.select(&selection, &room).await.expect("first");
            assert_eq!(&*first.file, format!("images/00{last}.jpg"));
            store = store.with_picker(ranks[rank]);
            let next = store.select(&selection, &room).await.expect("next");
            assert_eq!(&*next.file, format!("images/00{file}.jpg"));
        }
    }
    state.close().await;
}

#[tokio::test]
async fn repeated_paths_are_excluded_in_manifest_order_across_scopes_and_reloads() {
    let (state, store) = sample_store(Settings::default()).await;
    let store = store.with_picker(|len| usize::from(len == 2));
    sync_manifest(&state.db, &manifest(&[1, 1, 2, 1, 3, 1])).await;
    for (first, second) in [("", ""), ("group", "alias"), ("tag", "TAG")] {
        assert_eq!(
            select(&store, "r", first).await.as_deref(),
            Ok("images/001.jpg")
        );
        assert_eq!(
            select(&store, "r", second).await.as_deref(),
            Ok("images/003.jpg")
        );
    }
    sync_manifest(&state.db, &manifest(&[2, 4])).await;
    assert_eq!(
        select(&store, "r", "tag").await.as_deref(),
        Ok("images/004.jpg")
    );
    sync_manifest(&state.db, &manifest(&[4, 4, 4])).await;
    assert_eq!(
        select(&store, "r", "tag").await.as_deref(),
        Ok("images/004.jpg")
    );
    state.close().await;
}

#[tokio::test]
async fn reload_remaps_the_previous_path_within_each_interleaved_group() {
    let (state, store) = sample_store(Settings::default()).await;
    sync_manifest(&state.db, &manifest(&[2, 3, 4, 1])).await;
    let store = store.with_picker(|len| len - 1);
    for query in ["", "alias", "tag"] {
        assert_eq!(
            select(&store, "room", query).await.as_deref(),
            Ok("images/001.jpg")
        );
    }
    let updated = serde_json::json!({
        "version": 1, "pack": "packcon", "command": "팩콘",
        "categories": [{"name": "other"}, {"name": "group", "aliases": ["alias"]}],
        "items": [
            {"key": "else", "category": "other", "file": "images/001.jpg"},
            {"key": "else", "category": "other", "file": "images/004.jpg"},
            {"key": "tag", "category": "group", "file": "images/001.jpg"},
            {"key": "extra", "category": "group", "file": "images/003.jpg"},
            {"key": "tag", "category": "group", "file": "images/002.jpg"},
            {"key": "tag", "category": "group", "file": "images/001.jpg"}
        ]
    });
    sync_manifest(&state.db, &updated.to_string()).await;
    let store = store.with_picker(|_| 0);
    for (query, expected) in [("", "004"), ("group", "003"), ("TAG", "002")] {
        assert_eq!(
            select(&store, "room", query).await,
            Ok(format!("images/{expected}.jpg"))
        );
        assert_eq!(
            select(&store, "room", query).await.as_deref(),
            Ok("images/001.jpg")
        );
    }
    state.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_first_picks_after_a_reorder_share_one_room_history() {
    let (state, store) = sample_store(Settings::default()).await;
    sync_manifest(&state.db, &manifest(&[1, 2])).await;
    assert_eq!(
        select(&store, "room", "tag").await.as_deref(),
        Ok("images/001.jpg")
    );
    let mut files = vec![2; crate::MAX_MANIFEST_ITEMS];
    *files.last_mut().expect("last") = 1;
    sync_manifest(&state.db, &manifest(&files)).await;
    let selection = Arc::new(store.prepare("packcon", "tag").await.expect("selection"));
    let store = Arc::new(store);
    let start = Arc::new(tokio::sync::Barrier::new(16));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..16 {
        let store = Arc::clone(&store);
        let selection = Arc::clone(&selection);
        let start = Arc::clone(&start);
        tasks.spawn(async move {
            start.wait().await;
            store.select(&selection, "room").await.expect("image").file
        });
    }
    let mut first = 0;
    for file in tasks.join_all().await {
        match &*file {
            "images/001.jpg" => first += 1,
            "images/002.jpg" => {}
            other => panic!("unexpected file: {other}"),
        }
    }
    assert_eq!(first, 8);
    let next = store.select(&selection, "room").await.expect("next");
    assert_eq!(&*next.file, "images/002.jpg");
    state.close().await;
}

#[tokio::test]
async fn distinct_blobs_at_the_same_path_keep_their_bytes_but_are_excluded_together() {
    let state = TempState::open().await;
    let directory = tempfile::tempdir().expect("tempdir");
    let mut pack = sample_pack();
    pack.manifest = Some(manifest(&[1, 2, 2, 3]).into_bytes());
    pack.write(directory.path());
    let mut prepared =
        PreparedPack::from_dir("packcon", &directory.path().join("packcon")).expect("prepare");
    for item in &mut prepared.items[1..3] {
        "images/001.jpg".clone_into(&mut item.file);
    }
    sync_pack(&state.db, prepared).await.expect("sync");
    let store = Store::new(Arc::clone(&state.db), Settings::default(), None)
        .with_picker(|len| usize::from(len > 1));
    let selection = store.prepare("packcon", "tag").await.expect("selection");
    let first = store.select(&selection, "room").await.expect("first");
    assert_eq!(first.data.as_ref(), jpeg(2));
    assert_eq!(&*first.file, "images/001.jpg");
    let second = store.select(&selection, "room").await.expect("second");
    assert_eq!(second.data.as_ref(), jpeg(3));
    assert_eq!(&*second.file, "images/003.jpg");
    state.close().await;
}

#[tokio::test]
async fn catalog_and_category_list_keys_with_counts() {
    let (state, store) = sample_store(Settings::default()).await;
    let catalog = catalog(&store).await.expect("catalog");
    assert!(
        catalog.starts_with("[팩콘 목록] 총 4장 · 3개 키\n"),
        "{catalog}"
    );
    let swearing = store
        .rendered_category("packcon", "욕")
        .await
        .expect("category")
        .expect("known category");
    assert!(
        swearing.starts_with("[팩콘 · 욕설 · 욕] 3장\n"),
        "{swearing}"
    );
    assert!(swearing.ends_with("\n키: 썰스(2), vb"), "{swearing}");
    assert_eq!(
        store
            .rendered_category("packcon", "없음")
            .await
            .expect("lookup"),
        None
    );
    state.close().await;
}

#[tokio::test]
async fn missing_packs_unknown_keys_and_escaping_paths_fail() {
    let (state, store) = sample_store(Settings::default()).await;
    assert_eq!(select(&store, "room", "없는키").await, Err(Error::NotFound));
    for pack in ["", "../packcon", "Packcon", "missing"] {
        assert!(matches!(
            store.prepare(pack, "").await,
            Err(Error::PackNotFound(_))
        ));
    }
    let directory = tempfile::tempdir().expect("tempdir");
    sample_pack().write(directory.path());
    fs::write(directory.path().join("secret.jpg"), jpeg(9)).expect("outside file");
    let escaping = sample_manifest().replace("images/004.jpg", "../secret.jpg");
    fs::write(directory.path().join("packcon/manifest.json"), escaping).expect("rewrite manifest");
    assert_matches!(
        PreparedPack::from_dir("packcon", &directory.path().join("packcon")),
        Err(Error::InvalidManifest(_)),
    );
    state.close().await;
}

#[test]
fn the_content_digest_of_an_imported_pack_never_changes() {
    let directory = tempfile::tempdir().expect("tempdir");
    sample_pack().write(directory.path());
    let prepared =
        PreparedPack::from_dir("packcon", &directory.path().join("packcon")).expect("prepare pack");
    assert_eq!(
        prepared.content_sha256.as_slice(),
        decode_hex("bc8ba2531946e31b7a695698ea91b0beab05ead26abb97010e005f3572a0149d")
    );
}

#[test]
fn symlinks_leaving_the_pack_are_rejected_when_imported() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(directory.path().join("secret.jpg"), jpeg(9)).expect("outside file");
    let mut pack = sample_pack();
    pack.files.remove("images/004.jpg");
    pack.links.insert("images/004.jpg", "../../secret.jpg");
    pack.write(directory.path());
    assert!(PreparedPack::from_dir("packcon", &directory.path().join("packcon")).is_err());
}

#[test]
fn files_opened_outside_the_pack_are_rejected() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::create_dir(directory.path().join("pack")).expect("pack dir");
    fs::write(directory.path().join("secret.jpg"), jpeg(9)).expect("outside file");
    let root = PackRoot::open(&directory.path().join("pack")).expect("pack root");
    let outside = fs::File::open(directory.path().join("secret.jpg")).expect("outside file");
    let error = root.admit(outside).expect_err("outside file admitted");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

async fn remove_pack(state: &TempState) {
    let removed = state
        .exec("DELETE FROM emoticon_packs WHERE name = 'packcon'", vec![])
        .await
        .expect("remove pack");
    assert_eq!(removed, 1);
}

async fn blob_count(state: &TempState) -> i64 {
    state
        .db
        .read(|connection| {
            connection
                .query_row("SELECT count(*) FROM emoticon_blobs", [], |row| row.get(0))
                .map_err(sqlitedb::Error::from)
        })
        .await
        .expect("count blobs")
}

#[tokio::test]
async fn sync_is_idempotent_and_reloads_drop_stale_cache_and_orphan_blobs() {
    let (state, store) = sample_store(Settings::default()).await;
    let first = select(&store, "room", "죽어").await;
    assert_eq!(
        (first, entries(&store)),
        (Ok("images/004.jpg".to_owned()), 1)
    );

    let unchanged = sync_fixture_pack(&state.db, &sample_pack()).await;
    assert_eq!(
        (unchanged.status, unchanged.revision),
        (SyncStatus::Unchanged, 1)
    );

    let updated = sync_manifest(&state.db, &sample_manifest().replace("죽어", "살아")).await;
    assert_eq!((updated.status, updated.revision), (SyncStatus::Updated, 2));
    assert_eq!(select(&store, "room", "죽어").await, Err(Error::NotFound));
    assert_eq!(
        select(&store, "room", "살아").await,
        Ok("images/004.jpg".to_owned())
    );
    assert_eq!(entries(&store), 1);

    assert_eq!(blob_count(&state).await, 4);
    sync_manifest(&state.db, &manifest(&[1, 2])).await;
    assert_eq!(blob_count(&state).await, 2);

    remove_pack(&state).await;
    assert!(matches!(
        store.prepare("packcon", "").await,
        Err(Error::PackNotFound(_))
    ));
    assert_eq!(entries(&store), 0);
    state.close().await;
}

#[tokio::test]
async fn warming_fills_the_cache_within_its_budget_and_skips_missing_packs() {
    let empty = TempState::open().await;
    let missing = Store::new(Arc::clone(&empty.db), Settings::default(), None);
    assert_eq!(warm(&missing).await, Ok(0));
    empty.close().await;

    let (state, store) = sample_store(Settings::default()).await;
    assert_eq!(warm(&store).await, Ok(4));
    assert_eq!(store.stats().entries, 4);
    let tiny = Settings {
        max_cache_bytes: JPEG.len() + 3,
        ..Settings::default()
    };
    let tiny = Store::new(Arc::clone(&state.db), tiny, None);
    assert_eq!(warm(&tiny).await, Ok(1));
    assert!(tiny.stats().bytes <= JPEG.len() + 3);
    state.close().await;
}

#[tokio::test]
async fn warming_skips_images_larger_than_the_cache() {
    let state = TempState::open().await;
    let mut pack = sample_pack();
    pack.files.insert(
        "images/001.jpg".to_owned(),
        [JPEG.as_slice(), &[1; 500]].concat(),
    );
    sync_fixture_pack(&state.db, &pack).await;
    let settings = Settings {
        max_cache_bytes: 128,
        ..Settings::default()
    };
    let store = Store::new(Arc::clone(&state.db), settings, None);
    assert_eq!(warm(&store).await, Ok(3));
    assert_eq!(store.stats().entries, 3);
    state.close().await;
}

#[tokio::test]
async fn stopped_or_expired_warming_reports_interruption() {
    let (state, store) = sample_store(Settings::default()).await;
    let stop = AtomicBool::new(true);
    let far = Instant::now() + Duration::from_secs(30);
    assert_eq!(
        store.warm("packcon", &stop, far).await,
        Err(Error::Interrupted)
    );
    let running = AtomicBool::new(false);
    assert_eq!(
        store.warm("packcon", &running, Instant::now()).await,
        Err(Error::Interrupted)
    );
    state.close().await;
}

#[tokio::test]
async fn observer_separates_request_and_prewarm_paths() {
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let recorder = Arc::new(Recorder::default());
    let store = Store::new(
        Arc::clone(&state.db),
        Settings::default(),
        Some(recorder.clone()),
    );
    assert_eq!((warm(&store).await, warm(&store).await), (Ok(4), Ok(4)));
    select(&store, "room", "죽어").await.expect("select");
    let seen = recorder.take();
    let lookups: Vec<_> = seen.lookups.into_iter().collect();
    let outcomes: Vec<_> = seen.outcomes.into_iter().collect();
    let pairs = |rows: &[(&str, usize)]| -> Vec<(String, usize)> {
        rows.iter()
            .map(|(key, count)| ((*key).to_owned(), *count))
            .collect()
    };
    assert_eq!(
        lookups,
        pairs(&[("prewarm:hit", 4), ("prewarm:miss", 4), ("request:hit", 1)])
    );
    assert_eq!(
        outcomes,
        pairs(&[
            ("prewarm:hit", 4),
            ("prewarm:loaded", 4),
            ("request:hit", 1)
        ])
    );
    state.close().await;
}

#[tokio::test]
async fn stat_interval_defers_revision_checks_until_it_elapses() {
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let now = Arc::new(Mutex::new(Instant::now()));
    let clock = Arc::clone(&now);
    let settings = Settings {
        stat_interval: Duration::from_secs(2),
        ..Settings::default()
    };
    let store = Store::new(Arc::clone(&state.db), settings, None)
        .with_clock(Box::new(move || *clock.lock().expect("clock")));
    assert!(store.prepare("packcon", "죽어").await.is_ok());
    sync_manifest(&state.db, &sample_manifest().replace("죽어", "살아")).await;
    assert!(store.prepare("packcon", "죽어").await.is_ok());
    *now.lock().expect("clock") += Duration::from_secs(3);
    assert!(matches!(
        store.prepare("packcon", "죽어").await,
        Err(Error::NotFound)
    ));
    assert!(store.prepare("packcon", "살아").await.is_ok());
    state.close().await;
}

#[tokio::test]
async fn padded_pack_names_share_one_pack() {
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let recorder = Arc::new(Recorder::default());
    let store = Store::new(
        Arc::clone(&state.db),
        Settings::default(),
        Some(recorder.clone()),
    );
    let padded = store.prepare(" packcon ", "죽어").await.expect("padded");
    store.select(&padded, "room").await.expect("padded select");
    let plain = store.prepare("packcon", "죽어").await.expect("plain");
    store.select(&plain, "room").await.expect("plain select");
    let lookups = recorder.take().lookups;
    assert_eq!(entries(&store), 1);
    assert_eq!(
        lookups.into_iter().collect::<Vec<_>>(),
        [
            ("request:hit".to_owned(), 1),
            ("request:miss".to_owned(), 1)
        ]
    );
    state.close().await;
}

#[tokio::test]
async fn entry_limit_setting_caps_cached_images() {
    let settings = Settings {
        max_cache_entries: 2,
        ..Settings::default()
    };
    let (state, store) = sample_store(settings).await;
    assert_eq!(warm(&store).await, Ok(2));
    for query in ["죽어", "vb", "썰스"] {
        select(&store, "room", query).await.expect("select");
    }
    assert_eq!(store.stats().entries, 2);
    state.close().await;
}

async fn select_repeatedly(store: Arc<Store>, room: String) {
    for round in 0..100 {
        let _ = select(&store, &room, "").await;
        if round % 25 == 0 {
            let _ = catalog(&store).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_reloads_and_selections_never_resurrect_a_removed_pack() {
    let (state, store) = sample_store(Settings::default()).await;
    let store = Arc::new(store);
    let tasks: Vec<_> = (0..8)
        .map(|worker| {
            tokio::spawn(select_repeatedly(
                Arc::clone(&store),
                format!("room-{worker}"),
            ))
        })
        .collect();
    for round in 0..5 {
        let label = format!("죽어{round}");
        sync_manifest(&state.db, &sample_manifest().replace("죽어", &label)).await;
    }
    for task in tasks {
        task.await.expect("worker finished");
    }
    remove_pack(&state).await;
    let gone = (
        matches!(catalog(&store).await, Err(Error::PackNotFound(_))),
        entries(&store),
        matches!(
            store.prepare("packcon", "").await,
            Err(Error::PackNotFound(_))
        ),
    );
    assert_eq!(gone, (true, 0, true));
    state.close().await;
}

#[test]
fn oversized_manifests_are_rejected_before_parsing() {
    let directory = tempfile::tempdir().expect("tempdir");
    sample_pack().write(directory.path());
    let padding = " ".repeat(usize::try_from(MAX_MANIFEST_BYTES).expect("limit fits"));
    fs::write(
        directory.path().join("packcon/manifest.json"),
        format!("{}{padding}", sample_manifest()),
    )
    .expect("rewrite manifest");
    assert_matches!(
        PreparedPack::from_dir("packcon", &directory.path().join("packcon")),
        Err(Error::InvalidManifest(_)),
    );
}

#[test]
fn manifests_with_too_many_items_are_rejected() {
    let directory = tempfile::tempdir().expect("tempdir");
    let items: Vec<_> = (0..=4096)
        .map(|index| serde_json::json!({"key": format!("k{index}"), "category": "c", "file": "a.jpg"}))
        .collect();
    let manifest = serde_json::json!({"version": 1, "command": "팩콘", "categories": [{"name": "c"}], "items": items});
    Pack {
        manifest: Some(manifest.to_string().into_bytes()),
        files: std::iter::once(("a.jpg".to_owned(), jpeg(1))).collect(),
        links: std::collections::BTreeMap::new(),
    }
    .write(directory.path());
    let Err(Error::InvalidManifest(reason)) =
        PreparedPack::from_dir("packcon", &directory.path().join("packcon"))
    else {
        panic!("too many items must be rejected");
    };
    assert!(reason.contains("4096"), "{reason}");
}

fn largest_pack() -> Pack<'static> {
    let categories: Vec<_> = (0..256)
        .map(|index| serde_json::json!({"name": format!("c{index}"), "aliases": [format!("a{index}")]}))
        .collect();
    let items: Vec<_> = (0..4096)
        .map(|index| {
            serde_json::json!({
                "key": format!("k{}", index % 1024),
                "category": format!("c{}", (index % 1024) % 256),
                "file": format!("images/{}.jpg", index % 512),
            })
        })
        .collect();
    let manifest = serde_json::json!({"version": 1, "command": "팩콘", "categories": categories, "items": items});
    let files = (0..512)
        .map(|index| (format!("images/{index}.jpg"), jpeg(1)))
        .collect();
    Pack {
        manifest: Some(manifest.to_string().into_bytes()),
        files,
        links: std::collections::BTreeMap::new(),
    }
}

#[tokio::test]
async fn largest_accepted_manifest_compiles_and_answers_within_budget() {
    let state = TempState::open().await;
    let directory = tempfile::tempdir().expect("tempdir");
    largest_pack().write(directory.path());
    let prepared =
        PreparedPack::from_dir("packcon", &directory.path().join("packcon")).expect("prepare");
    assert_eq!(prepared.blobs.len(), 1);
    sync_pack(&state.db, prepared).await.expect("sync");
    let store = Store::new(Arc::clone(&state.db), Settings::default(), None);
    let started = Instant::now();
    let catalog = catalog(&store).await.expect("largest manifest compiles");
    assert!(catalog.starts_with("[팩콘 목록] 총 4096장 · 1024개 키\n"));
    let long_query = "가".repeat(100_000);
    assert_eq!(
        select(&store, "room", &long_query).await,
        Err(Error::NotFound)
    );
    for round in 0..2000 {
        select(&store, "room", &format!("k{}", round % 1024))
            .await
            .expect("select");
    }
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    state.close().await;
}

fn limited_images(store: Store) -> crate::Emoticons {
    crate::Emoticons::new(
        store,
        crate::RateLimiter::new(std::num::NonZeroUsize::MIN, Duration::from_secs(60)),
    )
}

fn image_request() -> crate::Request {
    crate::Request {
        pack: "packcon",
        query: "죽어".to_owned(),
        sub_arg: String::new(),
        room: "room".to_owned(),
        user: "user".to_owned(),
        at: Instant::now(),
    }
}

#[tokio::test]
async fn missing_blob_then_failed_reload_does_not_consume_an_image_request() {
    let (state, store) = sample_store(Settings {
        stat_interval: Duration::from_secs(60),
        ..Settings::default()
    })
    .await;
    let images = limited_images(store);
    let request = image_request();
    images
        .store()
        .prepare(request.pack, &request.query)
        .await
        .unwrap();
    remove_pack(&state).await;
    state
        .exec("DELETE FROM emoticon_blobs", vec![])
        .await
        .unwrap();
    assert_matches!(images.respond(&request).await, crate::Response::Text(_));
    sync_fixture_pack(&state.db, &sample_pack()).await;
    assert_matches!(images.respond(&request).await, crate::Response::Image(_));
    state.close().await;
}

#[tokio::test]
async fn cancellation_while_selecting_returns_only_the_unhanded_image_slot() {
    let (state, store) = sample_store(Settings {
        stat_interval: Duration::from_secs(60),
        ..Settings::default()
    })
    .await;
    let images = limited_images(store);
    let request = image_request();
    images
        .store()
        .prepare(request.pack, &request.query)
        .await
        .unwrap();
    {
        let mut selecting = std::pin::pin!(images.respond(&request));
        tokio::select! {
            biased;
            reply = &mut selecting => panic!("unexpected immediate reply: {reply:?}"),
            () = std::future::ready(()) => {}
        }
        assert_matches!(images.respond(&request).await, crate::Response::Text(reply) if reply.failure_log == "send_emoticon_rate_limit_failed");
    }
    assert_matches!(images.respond(&request).await, crate::Response::Image(_));
    assert_matches!(images.respond(&request).await, crate::Response::Text(reply) if reply.failure_log == "send_emoticon_rate_limit_failed");
    state.close().await;
}

#[tokio::test]
async fn live_image_replacement_within_stat_interval_reloads_and_serves_new_image() {
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let settings = Settings {
        stat_interval: Duration::from_secs(60),
        ..Settings::default()
    };
    let emoticons = crate::Emoticons::open(Arc::clone(&state.db), settings, None);
    emoticons
        .store()
        .prepare("packcon", "")
        .await
        .expect("prime catalog");

    let mut updated = sample_pack();
    updated.files.insert("images/004.jpg".to_owned(), jpeg(99));
    sync_fixture_pack(&state.db, &updated).await;

    let request = image_request();
    let crate::Response::Image(image) = emoticons.respond(&request).await else {
        panic!("stale blob must trigger reload and return updated image");
    };
    assert_eq!(image.data.as_ref(), jpeg(99).as_slice());
    state.close().await;
}

#[tokio::test]
async fn same_bytes_with_renamed_extension_updates_content_type() {
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let store = Store::new(Arc::clone(&state.db), Settings::default(), None);
    let before = store
        .select(
            &store.prepare("packcon", "죽어").await.expect("prepare"),
            "room",
        )
        .await
        .expect("before");
    assert_eq!(before.content_type, "image/jpeg");

    let mut renamed = sample_pack();
    let bytes = renamed.files.remove("images/004.jpg").expect("bytes");
    renamed.files.insert("images/004.webp".to_owned(), bytes);
    renamed.manifest = Some(
        sample_manifest()
            .replace("images/004.jpg", "images/004.webp")
            .into_bytes(),
    );
    let report = sync_fixture_pack(&state.db, &renamed).await;
    assert_eq!(report.status, SyncStatus::Updated);

    let after = store
        .select(
            &store.prepare("packcon", "죽어").await.expect("prepare"),
            "room",
        )
        .await
        .expect("after");
    assert_eq!(after.content_type, "image/webp");
    state.close().await;
}

fn swapped_manifest() -> String {
    serde_json::json!({
        "version": 1,
        "pack": "packcon",
        "command": "팩콘",
        "categories": [
            {"name": "협박"},
            {"name": "욕설", "aliases": ["욕"]},
            {"name": "추가"}
        ],
        "items": [
            {"key": "썰스", "category": "욕설", "file": "images/001.jpg"},
            {"key": "썰스", "category": "욕설", "file": "images/002.jpg"},
            {"key": "vb", "category": "추가", "file": "images/003.jpg"},
            {"key": "죽어", "category": "협박", "file": "images/004.jpg"}
        ]
    })
    .to_string()
}

async fn read_layout_repeatedly(store: Arc<Store>, room: String) {
    for _ in 0..40 {
        let catalog = catalog(&store).await.expect("no torn read");
        assert!(
            catalog.starts_with("[팩콘 목록] 총 4장 · 3개 키\n"),
            "{catalog}"
        );
        let _ = select(&store, &room, "").await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_category_layout_reloads_and_singleflight_cancel_stay_consistent() {
    let (state, store) = sample_store(Settings::default()).await;
    let store = Arc::new(store);
    let readers: Vec<_> = (0..4)
        .map(|worker| {
            tokio::spawn(read_layout_repeatedly(
                Arc::clone(&store),
                format!("r-{worker}"),
            ))
        })
        .collect();
    let swapped = swapped_manifest();
    for round in 0..6 {
        let manifest = if round % 2 == 0 {
            swapped.as_str()
        } else {
            &sample_manifest()
        };
        sync_manifest(&state.db, manifest).await;
    }
    for reader in readers {
        reader.await.expect("reader finished");
    }
    assert_eq!(store.flights_len(), 0);
    state.close().await;
}

#[tokio::test]
async fn remembered_picks_evict_incrementally_past_capacity() {
    let (state, store) = sample_store(Settings::default()).await;
    let selection = store.prepare("packcon", "썰스").await.expect("prepare");
    let mut previous = String::new();
    for room in 0..=512 {
        let image = store
            .select(&selection, &format!("room-{room}"))
            .await
            .expect("select");
        if room == 511 {
            previous = image.file.to_string();
        }
    }
    let next = store
        .select(&selection, "room-511")
        .await
        .expect("repeat room");
    assert_ne!(next.file.as_ref(), previous);
    state.close().await;
}
