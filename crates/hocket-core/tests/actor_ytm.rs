//! YouTube Music through the actor (docs/providers.md → *YouTube Music*), with the
//! InnerTube transport answered from recorded fixtures: anonymous and
//! signed-in accounts, the catalogue, the mirror sync, writes through the
//! outbox, home shelves and an expired sign-in.

#![cfg(feature = "sim")]

use std::sync::Arc;

use hocket_core::api::*;
use hocket_core::core::test_support::TestCore;
use hocket_core::subsonic::fake::FakeServer;
use hocket_core::ytm::fake::{endpoint, fake, players};
use hocket_core::ytm::http::{FakeYtmHttp, HttpResponse};

fn navidrome() -> FakeServer {
    let s = FakeServer::new("srv", "alice");
    s.add_song(FakeServer::song(
        "n1",
        "Navidrome Song",
        "al1",
        "ar1",
        200.0,
    ));
    s
}

fn ytm() -> FakeYtmHttp {
    fake(players(&[("VISIONOS", "player_visionos")]))
}

async fn add_ytm(t: &TestCore, cookies: Option<&str>) {
    t.run(Command::SignIn {
        setup: AccountSetup::YoutubeMusic {
            cookies: cookies.map(|c| Secret(c.into())),
            js_host: false,
            personalise: None,
        },
    })
    .await;
}

async fn accounts(t: &TestCore) -> Vec<AccountInfo> {
    match t.query(Query::Account).await {
        QueryResult::Account(a) => a.into_iter().collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    }
}

async fn wait_ytm_synced(t: &TestCore) {
    t.wait_until(60_000.0, |t| {
        t.events.all().iter().any(|e| {
            matches!(e, Event::SyncProgress { progress } if progress.finished && progress.server_id == "UCme")
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anonymous_youtube_music_searches_browses_and_keeps_its_catalogue() {
    let http = ytm();
    let t = TestCore::start_with_ytm("a", navidrome(), Arc::new(http.clone())).await;
    add_ytm(&t, None).await;
    let list = accounts(&t).await;
    let y = list
        .iter()
        .find(|a| a.kind == AccountKind::YoutubeMusic)
        .unwrap();
    assert_eq!(y.id, "ytm:anon");
    assert_eq!(y.source, "ytm");
    assert_eq!(list.len(), 1, "one account per install");
    assert!(!y.features.star && !y.features.library_sync && y.features.home_shelves);
    assert!(y.features.search && y.features.radio && !y.features.rate);
    // No server version to fall short of: setup never gates on it.
    assert!(y.capabilities.meets_floor);

    // A live search lands as server results, and its songs outlive it.
    let _ = t
        .query(Query::Search {
            server_id: String::new(),
            query: "daft punk get lucky".into(),
            limit: 10,
            include_server: true,
            request_id: "r1".into(),
        })
        .await;
    t.wait_until(10_000.0, |t| {
        t.events.all().iter().any(|e| matches!(e, Event::SearchResults { results } if results.from_server && results.tracks.iter().any(|x| x.server_id == "ytm")))
    })
    .await;
    let track = t
        .query(Query::Track {
            track: TrackRef::new("ytm", "4D7u5KF7SP8"),
        })
        .await;
    match track {
        QueryResult::TrackDetail(Some(tr)) => assert!(tr.title.starts_with("Get Lucky")),
        other => panic!("{other:?}"),
    }
    // Not the library.
    match t
        .query(Query::Tracks {
            server_id: "ytm:anon".into(),
            filter: None,
            sort: SortOrder::Title,
            descending: false,
            page: Page {
                offset: 0,
                limit: 50,
            },
        })
        .await
    {
        QueryResult::Tracks(p) => assert_eq!(p.total, 0),
        other => panic!("{other:?}"),
    }

    // An album page outside the library is fetched live, then kept.
    match t
        .query(Query::Album {
            id: "MPREb_K8qWMWVqXGi".into(),
        })
        .await
    {
        QueryResult::AlbumDetail(Some(a)) => {
            assert_eq!(a.name, "Random Access Memories");
            assert_eq!(a.server_id, "ytm");
        }
        other => panic!("{other:?}"),
    }
    let browses = http.endpoints().iter().filter(|e| *e == "browse").count();
    match t
        .query(Query::AlbumTracks {
            id: "MPREb_K8qWMWVqXGi".into(),
        })
        .await
    {
        QueryResult::TrackList(l) => assert_eq!(l.len(), 6),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        http.endpoints().iter().filter(|e| *e == "browse").count(),
        browses,
        "from the catalogue"
    );
    match t
        .query(Query::Artist {
            id: "UCRr1xG_2WIDs18a6cIiCxeA".into(),
        })
        .await
    {
        QueryResult::ArtistDetail(Some(a)) => assert_eq!(a.name, "Daft Punk"),
        other => panic!("{other:?}"),
    }
    match t
        .query(Query::ArtistTopSongs {
            id: "UCRr1xG_2WIDs18a6cIiCxeA".into(),
            count: 3,
        })
        .await
    {
        QueryResult::TrackList(l) => assert_eq!(l.len(), 3),
        other => panic!("{other:?}"),
    }

    // Anonymous adds go to the local saved list; nothing is sent to YouTube.
    t.run(Command::SetInLibrary {
        tracks: vec![TrackRef::new("ytm", "4D7u5KF7SP8")],
        added: true,
    })
    .await;
    t.run_for(2_000.0).await;
    assert!(!http.endpoints().iter().any(|e| e.starts_with("like/")));
    // An added song lists in the library (from its snapshot), not loved;
    // removed, it goes again.
    let in_library = |t: &TestCore| {
        let db = t.open_db();
        db.with_conn(|c| {
            Ok(c.query_row(
                "SELECT loved FROM tracks WHERE server_id = 'ytm' AND id = '4D7u5KF7SP8'",
                [],
                |r| r.get::<_, bool>(0),
            )
            .ok())
        })
        .unwrap()
    };
    assert_eq!(in_library(&t), Some(false));
    t.run(Command::SetInLibrary {
        tracks: vec![TrackRef::new("ytm", "4D7u5KF7SP8")],
        added: false,
    })
    .await;
    t.run_for(1_000.0).await;
    assert_eq!(in_library(&t), None);
    // Stars stay local too: the song lists again, loved, and the list
    // keeps it.
    t.run(Command::SetLoved {
        targets: vec![RatingTarget::Track {
            id: "4D7u5KF7SP8".into(),
            source: "ytm".into(),
        }],
        loved: true,
    })
    .await;
    t.run_for(1_000.0).await;
    assert!(!http.endpoints().iter().any(|e| e.starts_with("like/")));
    assert_eq!(in_library(&t), Some(true));
    let saved = t.open_db().local_saved().unwrap();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].starred && !saved[0].added);

    // Home gets YouTube Music's shelves, songs only.
    let _ = t.query(Query::HomeShelves).await;
    t.wait_until(10_000.0, |t| {
        t.events.all().iter().any(|e| matches!(e, Event::LibraryChanged { tables, .. } if tables.iter().any(|x| x == "home")))
    })
    .await;
    match t.query(Query::HomeShelves).await {
        QueryResult::HomeShelves(s) => {
            let quick = s
                .iter()
                .find(|s| s.id == "ytm:anon/quick-picks")
                .expect("quick picks");
            assert_eq!(quick.kind, HomeShelfKind::Tracks);
            assert!(!quick.tracks.is_empty());
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_in_youtube_music_syncs_and_writes_back_through_the_outbox() {
    let http = ytm();
    let t = TestCore::start_with_ytm("a", navidrome(), Arc::new(http.clone())).await;
    add_ytm(&t, Some("SAPISID=abc; SID=x")).await;
    t.wait_until(10_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::AccountChanged { account: Some(a) } if a.id == "UCme"))
    })
    .await;
    let y = accounts(&t)
        .await
        .into_iter()
        .find(|a| a.id == "UCme")
        .unwrap();
    assert_eq!(y.name, "YouTube Music (Test User)");
    assert!(
        y.features.star
            && y.features.library_sync
            && y.features.playlists
            && y.features.library_edit
    );
    t.run(Command::SyncLibrary { full: true }).await;
    wait_ytm_synced(&t).await;
    // The account's library is the `ytm` mirror.
    let lib = match t
        .query(Query::Tracks {
            server_id: "UCme".into(),
            filter: None,
            sort: SortOrder::Title,
            descending: false,
            page: Page {
                offset: 0,
                limit: 100,
            },
        })
        .await
    {
        QueryResult::Tracks(p) => p.items,
        other => panic!("{other:?}"),
    };
    assert!(lib.len() >= 4, "{}", lib.len());
    assert!(lib.iter().all(|x| x.server_id == "ytm"));
    let liked = lib.iter().find(|x| x.id == "4D7u5KF7SP8").unwrap();
    assert!(liked.loved);
    // The mixed playlist lists its songs only.
    match t
        .query(Query::PlaylistTracks {
            id: "PLmixed".into(),
            page: Page {
                offset: 0,
                limit: 50,
            },
        })
        .await
    {
        QueryResult::Tracks(p) => assert_eq!(p.items.len(), 4),
        other => panic!("{other:?}"),
    }

    // Unlike, then move the 4th listed song to 2nd: both reach YouTube.
    t.run(Command::SetLoved {
        targets: vec![RatingTarget::Track {
            id: "4D7u5KF7SP8".into(),
            source: "ytm".into(),
        }],
        loved: false,
    })
    .await;
    t.run(Command::PlaylistMove {
        playlist_id: "PLmixed".into(),
        from_index: 3,
        to_index: 1,
    })
    .await;
    t.wait_until(30_000.0, |_| {
        let e = http.endpoints();
        e.iter().any(|x| x == "like/removelike") && e.iter().any(|x| x == "browse/edit_playlist")
    })
    .await;
    let log = http.log.lock();
    let unlike = log
        .iter()
        .find(|r| endpoint(r) == "like/removelike")
        .unwrap();
    assert_eq!(unlike.json()["target"]["videoId"], "4D7u5KF7SP8");
    let edit = log
        .iter()
        .find(|r| endpoint(r) == "browse/edit_playlist")
        .unwrap()
        .json();
    assert_eq!(edit["actions"][0]["action"], "ACTION_MOVE_VIDEO_BEFORE");
    assert!(edit["actions"][0]["movedSetVideoIdSuccessor"].is_string());
    drop(log);

    // A new playlist goes to the account.
    t.events.clear();
    t.run(Command::CreatePlaylist {
        name: "New one".into(),
        tracks: vec![TrackRef::new("ytm", "4D7u5KF7SP8")],
    })
    .await;
    t.wait_until(30_000.0, |_| {
        http.endpoints().iter().any(|x| x == "playlist/create")
    })
    .await;
    assert!(!t
        .events
        .all()
        .iter()
        .any(|e| matches!(e, Event::Toast { toast } if toast.message.contains("Unknown server"))));

    // Logging out unloads its song that is playing.
    t.run(Command::PlayTracks {
        tracks: vec![TrackRef::new("ytm", "4D7u5KF7SP8")],
        start_index: 0,
        label: "x".into(),
        shuffle: false,
        start_position_ms: 0,
    })
    .await;
    t.wait_until(10_000.0, |t| {
        t.backend
            .log()
            .iter()
            .any(|c| matches!(c, hocket_core::audio::scripted::ScriptedCall::Load { .. }))
    })
    .await;
    let stops = |t: &TestCore| {
        t.backend
            .log()
            .iter()
            .filter(|c| matches!(c, hocket_core::audio::scripted::ScriptedCall::Stop))
            .count()
    };
    let before = stops(&t);
    t.run(Command::SignOut).await;
    assert!(stops(&t) > before, "its song was unloaded");
    assert!(accounts(&t).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anonymous_youtube_music_signs_in_to_google_keeping_its_ytm_data() {
    let http = ytm();
    let t = TestCore::start_with_ytm("upgrade", navidrome(), Arc::new(http.clone())).await;
    add_ytm(&t, None).await;
    // A song starred anonymously: kept in the local saved list.
    t.run(Command::SetLoved {
        targets: vec![RatingTarget::Track {
            id: "4D7u5KF7SP8".into(),
            source: "ytm".into(),
        }],
        loved: true,
    })
    .await;
    let saved = |t: &TestCore| -> i64 {
        t.open_db()
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM local_saved WHERE server_id = 'ytm'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
    };
    assert_eq!(saved(&t), 1);
    add_ytm(&t, Some("SAPISID=abc; SID=x")).await;
    t.wait_until(10_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::AccountChanged { account: Some(a) } if a.id == "UCme"))
    })
    .await;
    let list = accounts(&t).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "UCme");
    assert!(
        !t.events.all().iter().any(
            |e| matches!(e, Event::Error { message, .. } if message.contains("Log out first"))
        ),
        "the one allowed move to another account"
    );
    let rows: i64 = t
        .open_db()
        .with_conn(|c| Ok(c.query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(rows, 1, "the anonymous account's row went");
    assert_eq!(saved(&t), 1, "the local saved list stays (hidden)");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_sign_in_asks_to_sign_in_again() {
    let inner = ytm();
    let http = FakeYtmHttp::new(move |r| {
        if endpoint(r) == "account/account_menu" {
            return Some(HttpResponse::json(401, "{}"));
        }
        inner.answer(r)
    });
    let t = TestCore::start_with_ytm("a", navidrome(), Arc::new(http)).await;
    // A new sign-in Google refuses: setup hears that it failed.
    add_ytm(&t, Some("SAPISID=abc")).await;
    t.wait_until(10_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::YtmSignInFailed { message } if message.contains("didn't accept")))
    })
    .await;
    assert!(t.events.all().iter().any(
        |e| matches!(e, Event::Toast { toast } if toast.message.contains("signing in again"))
    ));
    assert!(accounts(&t)
        .await
        .iter()
        .all(|a| a.kind != AccountKind::YoutubeMusic));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_catalogue_album_that_fails_to_load_is_an_error_not_missing() {
    let t = TestCore::start_with_ytm("ytm-album-fail", navidrome(), Arc::new(ytm())).await;
    add_ytm(&t, None).await;
    // The fixtures answer nothing for this album: the fetch fails. The page
    // should offer a retry, which a "no such album" answer wouldn't.
    let id = "MPREb_unanswered";
    assert!(t.core.query(Query::Album { id: id.into() }).await.is_err());
    assert!(t
        .core
        .query(Query::AlbumTracks { id: id.into() })
        .await
        .is_err());
    // The core is still there: the next query is answered.
    assert!(matches!(
        t.query(Query::Account).await,
        QueryResult::Account(_)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn youtube_music_signed_in_retries_its_failed_downloads() {
    let t = TestCore::start_with_ytm("ytm-dl-retry", navidrome(), Arc::new(ytm())).await;
    add_ytm(&t, None).await;
    // A catalogue song (from a live search) pinned.
    let _ = t
        .query(Query::Search {
            server_id: String::new(),
            query: "daft punk get lucky".into(),
            limit: 10,
            include_server: true,
            request_id: "r1".into(),
        })
        .await;
    t.wait_until(10_000.0, |t| {
        t.events.all().iter().any(|e| matches!(e, Event::SearchResults { results } if results.from_server && results.tracks.iter().any(|x| x.server_id == "ytm")))
    })
    .await;
    t.run(Command::Pin {
        target: PinTarget::Track {
            id: "4D7u5KF7SP8".into(),
        },
        transcode: false,
    })
    .await;
    async fn download_jobs(t: &TestCore) -> usize {
        match t.query(Query::Jobs).await {
            QueryResult::Jobs(j) => j.iter().filter(|j| j.kind == JobKind::Download).count(),
            other => panic!("{other:?}"),
        }
    }
    t.wait_until(10_000.0, |t| {
        t.events.all().iter().any(|e| {
            matches!(e, Event::JobsChanged { jobs } if jobs.iter().any(|j| j.kind == JobKind::Download && matches!(j.state, JobState::Done | JobState::Failed)))
        })
    })
    .await;
    let before = download_jobs(&t).await;
    assert_eq!(before, 1);
    // Say it failed in a way a retry may fix (the account wasn't signed in
    // when it ran).
    t.open_db()
        .with_conn(|c| {
            c.execute(
                "UPDATE pin_tracks SET state = 'failed', failures = 1, permanent = 0 WHERE server_id = 'ytm'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    // Signed in (installed reachable, no probe to answer): fetched again.
    add_ytm(&t, None).await;
    assert_eq!(download_jobs(&t).await, before + 1);
}

/// The InnerTube transport with its account-menu check (a Google sign-in's
/// session check) held until the test releases it.
struct HeldMenu {
    inner: FakeYtmHttp,
    gate: Arc<tokio::sync::Semaphore>,
    answered: Arc<std::sync::atomic::AtomicBool>,
}

impl hocket_core::ytm::http::YtmHttp for HeldMenu {
    fn send(
        &self,
        req: hocket_core::ytm::http::HttpRequest,
    ) -> futures::future::BoxFuture<'static, Result<HttpResponse, String>> {
        if endpoint(&req) != "account/account_menu" {
            return self.inner.send(req);
        }
        let (gate, inner, answered) =
            (self.gate.clone(), self.inner.clone(), self.answered.clone());
        Box::pin(async move {
            let _permit = gate.acquire().await;
            let out = inner.send(req).await;
            answered.store(true, std::sync::atomic::Ordering::SeqCst);
            out
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_logout_during_the_google_sign_in_check_stays_logged_out() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let answered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let http = HeldMenu {
        inner: ytm(),
        gate: gate.clone(),
        answered: answered.clone(),
    };
    let t = TestCore::start_with_ytm("held", navidrome(), Arc::new(http)).await;
    // Dispatched, not run: settling would wait for the held check.
    t.dispatch(Command::SignIn {
        setup: AccountSetup::YoutubeMusic {
            cookies: Some(Secret("SAPISID=abc; SID=x".into())),
            js_host: false,
            personalise: None,
        },
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(accounts(&t).await.is_empty(), "still checking the session");
    t.dispatch(Command::SignOut);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    // The check answers after the logout: it signs nothing in.
    gate.add_permits(1);
    for _ in 0..200 {
        if answered.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(answered.load(std::sync::atomic::Ordering::SeqCst));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    t.run_for(1_000.0).await;
    assert!(accounts(&t).await.is_empty());
    let rows: i64 = t
        .open_db()
        .with_conn(|c| Ok(c.query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(rows, 0, "no account saved");
}

fn personalised_state(t: &TestCore) -> Option<serde_json::Value> {
    t.open_db().saved_state_get("ytm:personalised").unwrap()
}

async fn sign_in_anonymous(t: &TestCore, personalise: Option<bool>) {
    t.run(Command::SignIn {
        setup: AccountSetup::YoutubeMusic {
            cookies: None,
            // Plays need the JS host's signature timestamp.
            js_host: true,
            personalise,
        },
    })
    .await;
}

async fn reports_plays(t: &TestCore) -> bool {
    accounts(t)
        .await
        .into_iter()
        .find(|a| a.kind == AccountKind::YoutubeMusic)
        .unwrap()
        .features
        .report_play
}

async fn search(t: &TestCore, id: &str) {
    let _ = t
        .query(Query::Search {
            server_id: String::new(),
            query: "daft punk get lucky".into(),
            limit: 10,
            include_server: true,
            request_id: id.into(),
        })
        .await;
    t.wait_until(10_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::SearchResults { results } if results.from_server))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn personalised_anonymous_keeps_one_visitor_id_until_turned_off_or_logged_out() {
    let http = ytm();
    let t = TestCore::start_with_ytm("pers", navidrome(), Arc::new(http.clone())).await;
    let visitor_fetches = || {
        http.log
            .lock()
            .iter()
            .filter(|r| r.url.contains("sw.js_data"))
            .count()
    };

    sign_in_anonymous(&t, Some(true)).await;
    assert!(reports_plays(&t).await, "finished plays go to its history");
    search(&t, "r1").await;
    t.wait_until(5_000.0, |t| {
        personalised_state(t).is_some_and(|v| v["visitor"].is_string())
    })
    .await;
    let saved = personalised_state(&t).unwrap()["visitor"].clone();
    assert_eq!(visitor_fetches(), 1);

    // The platform's replay at start doesn't say: the install's choice and
    // its id hold, and the id isn't fetched again.
    sign_in_anonymous(&t, None).await;
    assert!(reports_plays(&t).await);
    search(&t, "r2").await;
    assert_eq!(visitor_fetches(), 1, "the saved id");
    assert_eq!(personalised_state(&t).unwrap()["visitor"], saved);

    // Turned off at setup: the id goes, and plays stay on this device.
    sign_in_anonymous(&t, Some(false)).await;
    assert!(!reports_plays(&t).await);
    assert!(personalised_state(&t).is_none());

    // A logout forgets it too.
    sign_in_anonymous(&t, Some(true)).await;
    assert!(personalised_state(&t).is_some());
    t.run(Command::SignOut).await;
    assert!(personalised_state(&t).is_none());

    // So does signing in to Google: that account has its own history.
    sign_in_anonymous(&t, Some(true)).await;
    assert!(personalised_state(&t).is_some());
    add_ytm(&t, Some("SAPISID=abc; SID=x")).await;
    t.wait_until(10_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::YtmSignedIn { account_id } if account_id == "UCme"))
    })
    .await;
    assert!(personalised_state(&t).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anonymous_saved_songs_list_without_a_sync() {
    let t = TestCore::start_with_ytm("saved", navidrome(), Arc::new(ytm())).await;
    add_ytm(&t, None).await;
    // What migration 19 carries over from the Hocket library: rows in the
    // local saved list, none of them on the mirror yet.
    let snapshot = Track {
        id: "saved1".into(),
        server_id: "ytm".into(),
        title: "Saved Song".into(),
        ..Default::default()
    };
    t.open_db()
        .with_conn(|c| {
            c.execute(
                "INSERT INTO local_saved(server_id, id, starred, added, snapshot, updated_at) VALUES ('ytm', 'saved1', 1, 0, ?1, 1)",
                [serde_json::to_string(&snapshot).unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
    // Restarted, with no sign-in replayed yet and no sync to come.
    let t = t.restart_unattached("saved").await;
    t.run_for(1_000.0).await;
    let loved = |t: &TestCore, id: &str| -> Option<bool> {
        t.open_db()
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT loved FROM tracks WHERE server_id = 'ytm' AND id = ?1",
                    [id],
                    |r| r.get::<_, bool>(0),
                )
                .ok())
            })
            .unwrap()
    };
    assert_eq!(loved(&t, "saved1"), Some(true), "listed from its snapshot");
    // A star before the platform signs the account in again stays local
    // too: nothing waits in the outbox for YouTube Music.
    t.run(Command::SetLoved {
        targets: vec![RatingTarget::Track {
            id: "saved1".into(),
            source: "ytm".into(),
        }],
        loved: false,
    })
    .await;
    t.run_for(1_000.0).await;
    assert!(t.open_db().local_saved().unwrap().is_empty());
    let outbox: i64 = t
        .open_db()
        .with_conn(|c| Ok(c.query_row("SELECT count(*) FROM outbox", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(outbox, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signing_in_from_anonymous_keeps_the_queue() {
    let t = TestCore::start_with_ytm("carry", navidrome(), Arc::new(ytm())).await;
    add_ytm(&t, None).await;
    t.run(Command::AddToQueue {
        tracks: vec![TrackRef::new("ytm", "4D7u5KF7SP8")],
        keys: vec![],
    })
    .await;
    assert_eq!(t.queue().await.total, 1);
    add_ytm(&t, Some("SAPISID=abc; SID=x")).await;
    t.wait_until(10_000.0, |t| {
        t.events
            .all()
            .iter()
            .any(|e| matches!(e, Event::AccountChanged { account: Some(a) } if a.id == "UCme"))
    })
    .await;
    t.run_for(1_000.0).await;
    let queue = t.queue().await;
    assert_eq!(queue.total, 1, "the queue came along");
    assert_eq!(queue.entries[0].item.track.id, "4D7u5KF7SP8");
    let db = t.open_db();
    assert!(db
        .saved_state_get_raw("session:ytm|anon")
        .unwrap()
        .is_none());
    assert!(db
        .saved_state_get_raw("session:ytm|UCme")
        .unwrap()
        .is_some());
}

/// The InnerTube transport with one `browse` page (by its browse id) held
/// until the test releases it.
#[derive(Clone)]
struct HeldBrowse {
    inner: FakeYtmHttp,
    browse_id: &'static str,
    gate: Arc<tokio::sync::Semaphore>,
    asked: Arc<std::sync::atomic::AtomicBool>,
    answered: Arc<std::sync::atomic::AtomicBool>,
}

impl HeldBrowse {
    fn new(browse_id: &'static str) -> HeldBrowse {
        HeldBrowse {
            inner: ytm(),
            browse_id,
            gate: Arc::new(tokio::sync::Semaphore::new(0)),
            asked: Default::default(),
            answered: Default::default(),
        }
    }

    async fn wait(flag: &std::sync::atomic::AtomicBool) {
        for _ in 0..500 {
            if flag.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("never happened");
    }
}

impl hocket_core::ytm::http::YtmHttp for HeldBrowse {
    fn send(
        &self,
        req: hocket_core::ytm::http::HttpRequest,
    ) -> futures::future::BoxFuture<'static, Result<HttpResponse, String>> {
        let held = endpoint(&req) == "browse"
            && req
                .body
                .as_deref()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
                .is_some_and(|b| b["browseId"].as_str() == Some(self.browse_id));
        if !held {
            return self.inner.send(req);
        }
        let this = self.clone();
        Box::pin(async move {
            this.asked.store(true, std::sync::atomic::Ordering::SeqCst);
            let _permit = this.gate.acquire().await;
            let out = this.inner.send(req).await;
            this.answered
                .store(true, std::sync::atomic::Ordering::SeqCst);
            out
        })
    }
}

fn catalogue_rows(t: &TestCore) -> i64 {
    t.open_db()
        .with_conn(|c| Ok(c.query_row("SELECT count(*) FROM catalogue", [], |r| r.get(0))?))
        .unwrap()
}

/// A fetch the old account started answers after a logout: it writes
/// nothing (an album page, and Home's shelves).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_catalogue_or_home_fetch_answered_after_a_logout_writes_nothing() {
    for (browse_id, query) in [
        (
            "MPREb_K8qWMWVqXGi",
            Query::Album {
                id: "MPREb_K8qWMWVqXGi".into(),
            },
        ),
        ("FEmusic_home", Query::HomeShelves),
    ] {
        let http = HeldBrowse::new(browse_id);
        let t = TestCore::start_with_ytm(browse_id, navidrome(), Arc::new(http.clone())).await;
        add_ytm(&t, None).await;
        t.run_for(1_000.0).await;
        assert_eq!(catalogue_rows(&t), 0, "{browse_id}: nothing kept yet");
        let core = t.core.clone();
        let asking = tokio::spawn(async move { core.query(query).await });
        HeldBrowse::wait(&http.asked).await;
        t.dispatch(Command::SignOut);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        t.run_for(500.0).await;
        assert!(accounts(&t).await.is_empty());
        http.gate.add_permits(1);
        HeldBrowse::wait(&http.answered).await;
        let _ = asking.await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        t.run_for(1_000.0).await;
        assert_eq!(
            catalogue_rows(&t),
            0,
            "{browse_id}: written after the logout"
        );
    }
}

/// YouTube Music shows no length for an artist's top songs: the one the
/// player finds reaches the now-playing entry (the seek bar reads it there)
/// and stays with the song.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_song_without_a_length_takes_the_players() {
    let t = TestCore::start_with_ytm("a", navidrome(), Arc::new(ytm())).await;
    add_ytm(&t, None).await;
    let top = match t
        .query(Query::ArtistTopSongs {
            id: "UCRr1xG_2WIDs18a6cIiCxeA".into(),
            count: 3,
        })
        .await
    {
        QueryResult::TrackList(l) => l[0].clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(top.duration_ms, 0, "top songs come without a length");
    t.run(Command::PlayTracks {
        tracks: vec![TrackRef::new("ytm", &top.id)],
        start_index: 0,
        label: "Top".into(),
        shuffle: false,
        start_position_ms: 0,
    })
    .await;
    t.wait_until(10_000.0, |t| {
        t.backend
            .log()
            .iter()
            .any(|c| matches!(c, hocket_core::audio::scripted::ScriptedCall::Load { .. }))
    })
    .await;
    let key = t.queue().await.current.unwrap().item.key;
    t.run(Command::BackendReport {
        report: BackendReport::Ready {
            key,
            duration_ms: Some(215_000),
        },
    })
    .await;
    assert_eq!(t.queue().await.current.unwrap().track.duration_ms, 215_000);
    assert!(t.events.all().iter().any(|e| matches!(
        e,
        Event::NowPlayingChanged { entry: Some(en) } if en.track.id == top.id && en.track.duration_ms == 215_000
    )));
    match t
        .query(Query::Track {
            track: TrackRef::new("ytm", &top.id),
        })
        .await
    {
        QueryResult::TrackDetail(Some(tr)) => assert_eq!(tr.duration_ms, 215_000, "kept"),
        other => panic!("{other:?}"),
    }
}
