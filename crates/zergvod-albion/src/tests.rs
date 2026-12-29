//! The whole path, from recorded answers to reviews, clips, stats and webhook messages.

use serde_json::json;
use zergvod_core::time::iso_utc;
use zergvod_core::{AlbionConfig, AlbionServer, CaptureModeKind, ClipSidecar, VideoCodec};

use crate::test_support::{FakeFetch, GOLDEN_START_MS};
use crate::{Albion, AlbionError};

fn config() -> AlbionConfig {
    AlbionConfig {
        player_name: "qubitman".into(),
        server: AlbionServer::Asia,
        ..AlbionConfig::default()
    }
}

fn sidecar() -> ClipSidecar {
    let mut sidecar = ClipSidecar::new(
        "Albion_x.mp4",
        0,
        600_000,
        1920,
        1080,
        60,
        1,
        VideoCodec::H264,
        CaptureModeKind::Window,
        None,
    );
    sidecar.start_unix_ms = GOLDEN_START_MS;
    sidecar
}

fn search() -> serde_json::Value {
    json!({"players": [
        {"Id": "old", "Name": "QubitMan", "KillFame": 10, "DeathFame": 0},
        {"Id": "ME", "Name": "QubitMan", "KillFame": 500, "DeathFame": 1, "GuildName": "VERMIN"},
        {"Id": "other", "Name": "QubitMan2", "KillFame": 9000}
    ]})
}

fn kill_at(offset_secs: i64) -> serde_json::Value {
    json!({"EventId": 7, "TimeStamp": iso_utc(GOLDEN_START_MS + offset_secs * 1_000),
        "numberOfParticipants": 1, "TotalVictimKillFame": 100,
        "Killer": {"Id": "ME", "Name": "QubitMan"}, "Victim": {"Name": "Bob"}})
}

fn albion(fetch: &FakeFetch) -> (tempfile::TempDir, Albion) {
    let dir = tempfile::tempdir().expect("tempdir");
    let albion = Albion::with_fetch(dir.path().to_path_buf(), Box::new(fetch.clone()));
    (dir, albion)
}

#[test]
fn without_a_name_nothing_makes_a_request() {
    let fetch = FakeFetch::default();
    let (_dir, albion) = albion(&fetch);
    let cfg = AlbionConfig {
        webhook: true,
        webhook_url: "https://discord.com/api/webhooks/1/a".into(),
        stats: true,
        silver: true,
        battles: true,
        ..AlbionConfig::default()
    };
    assert!(matches!(
        albion.lookup_player(&cfg),
        Err(AlbionError::NoPlayerName)
    ));
    assert!(albion.poll(&cfg).is_err());
    assert!(albion.review(&cfg, &sidecar()).is_err());
    assert!(albion.take_due(&cfg, 0, 0).is_empty());
    assert!(fetch.requests().is_empty());
}

#[test]
fn reviews_the_recording_with_the_most_active_character() {
    let fetch = FakeFetch::default()
        .answer("/search?q=qubitman", &search())
        .answer("/players/ME/kills", &json!([kill_at(10), kill_at(10)]))
        .answer("/players/ME/deaths", &json!([]));
    let (_dir, albion) = albion(&fetch);
    let player = albion.lookup_player(&config()).expect("player");
    assert_eq!(
        (player.id.as_str(), player.guild.as_str()),
        ("ME", "VERMIN")
    );
    let outcome = albion.review(&config(), &sidecar()).expect("review");
    assert_eq!(outcome.partial, None);
    assert!(outcome.battles.is_empty());
    assert_eq!(
        (outcome.review.kills, outcome.review.fights[0].t),
        (1, 10.0)
    );
    assert_eq!(outcome.review.start_utc, iso_utc(GOLDEN_START_MS));
    assert_eq!(fetch.requests().len(), 3, "the search is asked once");
    assert!(fetch.requests()[0].starts_with("https://gameinfo-sgp.albiononline.com/api/gameinfo/"));
}

#[test]
fn a_silent_killboard_gives_a_partial_review_after_three_tries() {
    let fetch = FakeFetch::default()
        .answer("/search?q=", &search())
        .answer("/players/ME/kills", &json!([kill_at(10)]));
    let (_dir, albion) = albion(&fetch);
    let outcome = albion.review(&config(), &sidecar()).expect("review");
    assert_eq!(
        outcome.partial.as_deref(),
        Some("Albion killboard didn't answer (deaths): HTTP 404")
    );
    assert_eq!(outcome.review.kills, 1);
    let deaths = fetch.requests();
    assert_eq!(deaths.iter().filter(|u| u.ends_with("/deaths")).count(), 3);
}

#[test]
fn an_unknown_player_still_gets_a_review_but_a_failed_search_does_not() {
    let fetch = FakeFetch::default().answer("/search?q=", &json!({"players": []}));
    let (_dir, first) = albion(&fetch);
    let outcome = first.review(&config(), &sidecar()).expect("review");
    assert_eq!(
        outcome.partial.as_deref(),
        Some("Player 'qubitman' was not found on asia")
    );
    let (_dir, second) = albion(&FakeFetch::default());
    assert!(matches!(
        second.review(&config(), &sidecar()),
        Err(AlbionError::Network(_))
    ));
}

#[test]
fn due_events_get_a_clip_stats_and_one_message() {
    let fetch = FakeFetch::default()
        .answer("/search?q=", &search())
        .answer("/players/ME/kills", &json!([kill_at(10)]))
        .answer("/players/ME/deaths", &json!([]))
        .answer("/api/webhooks/1/token", &json!({}));
    let (dir, albion) = albion(&fetch);
    let cfg = AlbionConfig {
        auto_clips: true,
        stats: true,
        webhook: true,
        webhook_url: "https://discord.com/api/webhooks/1/token".into(),
        ..config()
    };
    albion.poll(&cfg).expect("poll");
    let now = GOLDEN_START_MS + 60_000;
    let due = albion.take_due(&cfg, now, GOLDEN_START_MS);
    assert_eq!(due.len(), 1);
    assert!(due[0].post && due[0].clip.is_some());
    assert!(albion.take_due(&cfg, now, GOLDEN_START_MS).is_empty());
    assert_eq!(albion.stats_summary(&cfg).map(|s| s.kills), Some(1));
    assert_eq!(albion.stats_summary(&config()), None);

    let big = dir.path().join("big.mp4");
    let file = std::fs::File::create(&big).expect("file");
    file.set_len(10 * 1024 * 1024).expect("size");
    let small = dir.path().join("small.mp4");
    std::fs::write(&small, b"clip").expect("file");
    for clip in [&big, &small] {
        albion
            .post_webhook(&cfg, &due[0], Some(clip))
            .expect("posted");
    }
    assert_eq!(fetch.files(), [None, Some(small)]);

    let wrong = AlbionConfig {
        webhook_url: "https://example.com/api/webhooks/1/a".into(),
        ..cfg
    };
    assert!(matches!(
        albion.post_webhook(&wrong, &due[0], None),
        Err(AlbionError::BadWebhook)
    ));
}

#[test]
#[ignore = "asks the public servers"]
fn live_player_and_price() {
    let dir = tempfile::tempdir().expect("tempdir");
    let albion = Albion::new(dir.path().to_path_buf());
    let cfg = AlbionConfig {
        player_name: "QubitMan".into(),
        ..config()
    };
    let player = albion.lookup_player(&cfg).expect("player");
    let bag = json!({"Equipment": {"Bag": {"Type": "T4_BAG", "Quality": 1}}});
    let price = albion.gear_value(&cfg, &bag);
    println!("found: {}, T4 bag: {price}", !player.id.is_empty());
    assert!(price > 0.0);
}
