# Providers and YouTube Music

Hocket reaches its music through a **provider**: a source-neutral trait with one implementation
for Navidrome and one for YouTube Music. An install uses one source, chosen at setup ("Where's
your music?"): one Navidrome server, or one YouTube Music account (signed in with Google, or
anonymous). It stays on that source until the user logs out. Audiobookshelf and podcasts may come
later. The spikes behind the YouTube Music choices are in [spikes/](spikes/README.md).

## Decisions

| Topic | Decision |
|---|---|
| ToS | Use the unofficial InnerTube API. It's always on, with no build flag and no Play Store build. |
| Client | A slim InnerTube client of our own in `hocket-core` (rustypipe is unmaintained and its stream extraction is broken). Streams come from the `VISIONOS` player client first, which needs no JS or PO token. |
| YTM accounts | Anonymous, signed in, or signed in with Premium. Premium is detected, not chosen. Each device signs in to Google itself; cookies never leave the device. |
| YTM library | Liked songs, library songs, uploads, saved albums and artists, and playlists are mirrored. The catalogue is fetched live and cached. |
| Anonymous YTM | Stars and adds stay in a local saved list on the device. Nothing is synced. Opt-in *Personalise recommendations* (setup) keeps one visitor id per install and sends it history pings, so YouTube Music's own Home recommends from what you play. |
| Offline | YouTube Music tracks use the stream cache and pinned downloads. |
| Write-back | Star means Like. Playlist edits, history, and library adds and removes are written back. There's no dislike, and ratings are hidden. |
| Format | AAC. itag 140 (128k) through visionOS is the baseline and the fallback. For Premium, the web client tries itag 141 (256k), with the signature, `n` and PO token from the platform's JS host. If that fails, playback drops back to 140. |
| Content | Songs only. Your own uploads count as songs. |
| Lyrics | YouTube Music lyrics, then LRCLIB. |
| Autoplay | YouTube Music radio for YouTube Music seeds. |
| Cast | The direct googlevideo URL, fetched just in time. No proxy. |
| Stream fallback | None: no coordinator resolving or relaying, and no remote client config. Breakages are fixed with app updates. |
| Trait shape | Music items plus capability flags; tracks carry `kind` and a resume position for spoken content later. |

## The provider layer

- **The trait.** `crates/hocket-core/src/provider/` defines `Provider`: `capabilities()`, a paged
  `library_page`, `search`, `album`/`artist`/`track` browse, `resolve_stream`, `download_url`,
  `cover_art_url`, `download_to_file`, `write`, `report_play`, `lyrics`, `radio`,
  `home_shelves`, plus defaulted `playlists`, `playlist`, `artist_top_tracks`, `stream_failed`,
  `resolves_live` and `cached_stream`. The stream descriptor is `ResolvedStream` (URL, headers,
  expiry, container and codec, gain, range support, `max_range`, `variant`). A method a provider
  can't serve answers `ProviderError::Unsupported`; `ProviderError` is `SubsonicError`
  re-exported, since its variants (auth, network, not found, …) are already the generic set the
  outbox, jobs and problems classify.
- **One provider.** The core holds the signed-in account and its one `Arc<dyn Provider>`. Every
  caller goes through it: scrobbles through `report_play`, playback and downloads through
  `resolve_stream`/`download_url`, lyrics through `lyrics`, artwork through `cover_art_url`, the
  coordinator's Navidrome worker through `library_page`/`track`/`download_url`.
- **What stays Subsonic.** `NavidromeProvider` wraps `SubsonicApi`, which stays Navidrome's own
  client and test seam. `Provider::navidrome()` hands the client to work that is Subsonic through
  and through: the mirror sync's endpoint walk (`LibrarySync`), smart playlists over the native
  API, the outbox's playlist edits by index, the play-queue save and the capability probe.
- **`resolve_stream` is async; `Downloads::resolve_with` isn't.** Navidrome's answer is ready at
  once, so `resolve_with` takes it with `now_or_never`; a provider that must go to the network
  plays through the stream reader, which awaits it.
- **Track references.** `TrackRef {source, id}` is in queue items, the session context, saved
  queues, ops on the wire, autoplay items, stash entries, undo, scrobble dedupe records,
  prime/handoff messages, AutoMix entries and pending scrobbles. `source` names where the id is
  valid: the server id for Navidrome, one global `ytm` for YouTube Music (video ids are the same
  for every account, so signing in from anonymous orphans no pins, cache entries or queue items).
  The outbox, play history, pins and the stream cache are keyed `(server_id, track_id)`, which is
  the reference. Song commands and queries (`PlayTracks`, `AddToQueue`, `ActionTarget::Tracks`,
  `Query::Track`, …) take `TrackRef`s. Still bare, because they act on the playing song or a pin:
  lyrics, related, analysis, media source, export, song link, `PinTarget::Track`, and album,
  artist and playlist ids.
- **Home.** `Query::HomeShelves` answers Hocket's Continue listening and the account's shelves.
  Navidrome's come from the mirror (Recently added, Most played, Recently played), so Home never
  waits on the network. YouTube Music has no such mirror, so its shelves come live from
  `Provider::home_shelves` (below). Shelves are Home sections named `shelf:<shelf id>` in the
  synced `home.sections`, and order, hide and restyle like the rest.

## YouTube Music

### Where things live

`crates/hocket-core/src/ytm/`:

- `clients.rs`: every client profile in one table (`VISIONOS`, `ANDROID_VR`, `IOS`, `WEB_REMIX`,
  `TV`) and `PLAYER_CHAIN`.
- `client.rs`: one call per InnerTube endpoint, with `visitorData` from `sw.js_data` (refetched
  after 6 h, or pinned for good when personalised) and, signed in, the cookies and `SAPISIDHASH`
  (`auth.rs`). `http.rs` is the transport.
- `parse.rs`: pure parsers that walk for the item renderers rather than fixed paths.
- `player.rs`: the client chain and the `JsHost` callback.
- `provider.rs`: `YtmProvider`.
- `js/`: the vendored EJS solver and `host.js`.
- `fixtures/` and `fake.rs`: recorded answers and a fake transport.

The actor side is `core/handlers/youtube_music.rs` (sign-in, the JS host bridge),
`catalogue.rs`, `local_saved.rs` and `remote_streams.rs`; the mirror walk is
`LibrarySync::for_provider`.

### Accounts

- **Setup.** `AccountSetup::YoutubeMusic { cookies, js_host }`. Without cookies it installs at
  once as `ytm:anon`. With cookies the session is checked through `account/account_menu`, whose
  channel (`UC…`) becomes the account id. Signing in from anonymous replaces the anonymous account
  (an allowed upgrade); its local saved list, pins, cache and queue items stay, since they name the
  `ytm` source. Signing in to a different Google account than the current one is refused until
  logout.
- **Personalised anonymous.** `AccountSetup::YoutubeMusic { personalise: Some(true) }` without
  cookies keeps one `visitorData` for the install (`InnerTube::pin_visitor`: no 6 h refetch, and a
  "not a bot" answer doesn't replace it). The id is saved in `saved_state` `ytm:personalised`,
  which a logout wipes; a Google sign-in, or `Some(false)` at setup, forgets it. `None` (the
  platforms' replay at start) keeps the install's choice. With the JS host (it gives the ping's
  signature timestamp; a failure is retried), finished plays then ping history under the id
  (`report_play` capability on). A Google sign-in drops the anonymous plays still unsent. Requests
  that start together each fetch an id: the first stored and saved is kept. Measured on 14 Dec
  2026, a fresh visitor's home turned from generic shelves to "Song mixes", "Trending songs for
  you", "Music videos for you" and others built from about ten pinged songs within minutes. The ping counts only when it names the visitor
  (`X-Goog-Visitor-Id`); without it, nothing changes.
- **Expired cookies.** A refused session toasts "sign in again" and emits `YtmSignInExpired`.
  Cookie rotation isn't handled.
- **Where the cookies live.** Each platform keeps its sign-in OS-encrypted under one fixed key
  (`ytm`) and replays it on start. Desktop signs in through a `BrowserWindow`
  (`main/ytm-signin.ts`: own partition, cleared each time, plain Chrome UA;
  `HOCKET_FAKE_YTM_SIGNIN` for e2e). Android uses `YtmSignInActivity` (a WebView without `; wv`,
  cookies cleared first) and `YtmLogin` for the keystore replay.
- **Premium.** A first guess from the account menu (no "Get Music Premium" upsell, shown as
  `capabilities.serverVersion = "premium"`), then learned from 141: a signed-in account with a JS
  host tries the web client first until it has seen its formats. 141 offered means Premium, only
  140 means not. A web failure tries again after 30 min.
- YouTube Music accounts report `capabilities.meetsFloor = true`.

### Library and catalogue

- **Mirror.** Signed in, liked songs (`VLLM`, starred), library songs (`FEmusic_liked_videos`) and
  uploads are the tracks; saved albums and artists and the account's playlists (without Liked
  Music) are mirrored. Each sync is a full walk (there's no incremental endpoint), paced by the
  usual sync interval. List queries naming the account read the `ytm` mirror (`library_scope`).
  Anonymous has no library to sync.
- **Songs-only filter.** YouTube Music labels many *album* tracks `MUSIC_VIDEO_TYPE_OMV`, so album
  pages count all their tracks as songs. Elsewhere ATV, uploads and untyped items are songs, and
  OMV/UGC/episodes are hidden. The mirror lists songs only; edits by position are mapped onto the
  live, unfiltered order at flush time (`setVideoId`s; inserts are an add then a move; a move to
  the end stays clear of hidden entries).
- **Catalogue.** Search results, album and artist pages, home shelves and radio picks are kept in
  the `catalogue` table. `track_ref`/`tracks_by_refs` fall back to it, and album, artist,
  artist-albums and top-songs queries answer from it or fetch live (ids are recognised by shape:
  `MPRE…`, `UC…`). List queries never read it, so it isn't the library. Provider answers are also
  TTL-cached in memory (30 min).
- **The local saved list (anonymous).** An account without a library of its own
  (`ProviderCapabilities::library_edit` false, i.e. anonymous YouTube Music) keeps its stars and
  "Add to library" / "Remove from library" (`Command::SetInLibrary`) in the device's database
  (`db::local_saved`, `core/handlers/local_saved.rs`). It's local only and never synced. Signed
  in, stars and adds go to YouTube Music.

### Playback

- **The stream reader** carries YouTube Music on both platforms. Ranges are bounded (1 MiB first,
  then 8 MiB; `ResolvedStream::max_range`), headers carry the resolving client's User-Agent, and a
  403/410 calls `Provider::stream_failed` (a 403 marks that client broken for 30 min) and
  re-resolves the same range. No transcoding profile applies.
- **Cache key.** The stream cache stays keyed by (source, track, profile). A different variant
  changes the content length or type, which already discards cached spans rather than mixing them;
  `ResolvedStream::variant` (the itag) is carried but not part of the key.
- **Gain.** `loudnessDb` becomes the track gain (negated) when nothing was scanned. It's known once
  the reader has resolved the stream, so the very first play of a track can miss it.
- **Pins** keep the stream (`download_to_file` in bounded ranges, re-resolving on a refusal).
- **Priming.** `audio::padding::parse_mp4_edit_list` reads the single edit; the desktop decoder
  skips `media_time` (1600 frames) and plays `segment_duration` frames when there's no iTunSMPB.
  Media3 applies the edit list itself on Android. AutoMix records are keyed
  `AnalysisKey::ytm(videoId, 140)`; with both platforms trimming, the priming correction is 0.
- **Client chain.** `player` requests try `VISIONOS` → `ANDROID_VR` → `IOS` → the web client
  (only with a JS host) → `TV` (only with a JS host that serves it, see the coordinator below).
  The client that answered last goes first. Premium with a JS host puts the web client first for
  141 and falls back to the chain for 140. The no-JS clients never send the session.
  `HOCKET_YTM_FORCE_WEB=1` skips every client but the JS host's (for live checks).

### The JS host

- **The script comes from the core.** `Query::YtmJsHostScript` returns one script both platforms
  run in a hidden page on `https://www.youtube.com`: yt-dlp's EJS solver (`ytm/js/ejs-*.min.js`,
  0.8.0 from github.com/yt-dlp/ejs releases, vendored unmodified; Unlicense, bundling meriyah (ISC)
  and astring (MIT)) and our `ytm/js/host.js` (`hocketYtm.prepare` / `hocketYtm.decipher`). The
  solver parses the current `base.js` (found through `iframe_api`) and runs the player's own
  signature and `n` functions; the preprocessed player is cached until the player changes. The
  core asks through `Event::YtmJsRequest` and gets `Command::YtmJsAnswer` back.
- **PO token.** Minted in the page with BotGuard, as BgUtils / NewPipe's `PoTokenWebView` do
  (`jnn/v1/Create`, the VM's snapshot, `GenerateIT`, the minter). It works headlessly. A token
  bound to the visitor data gets googlevideo's 403 after the first MiB (the GVS wall); one bound to
  the **video id** streams the whole file, so `prepare` mints for the video id. Minting failures
  answer `poToken: null` and the chain carries on.
- **Platforms.** Desktop: `main/ytm-js-host.ts`, a hidden `BrowserWindow` (own partition, plain
  Chrome UA, muted) on `www.youtube.com/robots.txt`, made on the first request and closed after
  10 min idle. Android: `playback/YtmJsHost.kt` + `WebViewJsPage.kt` (a WebView never shown,
  `loadDataWithBaseURL("https://www.youtube.com/")`, results through a JavaScript interface since
  `evaluateJavascript` can't await), served from `CoreHost` for the life of the core, so it answers
  whether or not the playback service runs. Both set `js_host: true`.
- **Live check** (`HOCKET_LIVE_YTM=1 xvfb-run … pnpm test:e2e e2e/ytm-js-live.spec.ts`, real core,
  anonymous, with `HOCKET_YTM_FORCE_WEB=1`), 16 Nov 2026 from the dev host: signature timestamp
  read, PO token minted, the stream resolved by the web client (140) and fetched past the first MiB
  without a refusal.

### Writes, lyrics, radio, home

- **Writes.** Like/unlike for songs, albums save via their `OLAK5uy_…` playlist, artists
  subscribe, playlists create/rename/delete/add/remove/move; ratings and the play queue are no-ops.
  History is a ping of the web player's `videostatsPlaybackUrl` on a finished scrobble, signed in
  or personalised anonymous. The `player` call carries the JS host's signature timestamp and PO
  token: without the current timestamp the web player answers "The page needs to be reloaded" with
  no tracking URLs. Signed in,
  "Add to library" on a song is a like (the web app's own add needs per-item menu tokens a
  reference lacks). Capability flags hide ratings and dislike.
- **Lyrics** come from the YouTube Music lyrics tab (`ANDROID_MUSIC` `timedLyricsData` for synced
  cues with `WEB_REMIX` plain-text fallback); when external lyrics are enabled, LRCLIB fills
  missing lyrics and upgrades unsynced ones.
- **Radio** (`RDAMVM<id>`) feeds autoplay's similar-songs step and Related.
- **Home.** Live shelves are fetched in the background, cached for 30 min and announced with
  `LibraryChanged {tables: ["home"]}`; they're `<accountId>/<slug>` shelves, on by default, with
  the songs-only filter applied.

### Tests

Recorded fixtures (search, album, artist, playlist with hidden videos, home, next, lyrics, the
player clients) in `ytm/tests.rs`; library and write answers are hand-made in the web client's
shapes (nothing signed in was recorded). Also: chain ordering and skipping, 141 via a fake JS
host, the TV app with a session and its fallback, ranged downloads with a mid-stream refusal, the
reader's re-resolve and bounded ranges (`stream_reader::googlevideo_tests`), the catalogue table,
the edit-list parser, `tests/actor_ytm.rs` (anonymous catalogue, the local saved list, home;
signed-in sync and outbox writes; expired sign-in), desktop unit tests and
`e2e/youtube-music.spec.ts`, Android `YtmLoginTest`, `YtmJsHostTest` and a replay case in
`CoreHostReplayTest`.

The live smoke test (`cargo test -p hocket-core --features decode --test ytm_live -- --ignored`),
16 Nov 2026 from the dev host: search 1.5 s (3 requests); resolve via VISIONOS, itag 140,
5,983,881 bytes, gain −3.14 dB, 0.28 s; first 1 MiB range 0.8 s; whole stream in bounded ranges
8.2 s; Symphonia decoded 369.6 s with the 1600-frame priming trimmed.

### Not verified

- Google sign-in on a real Android device and in the desktop window (does Google accept them?),
  and how long the cookies last.
- Premium detection and itag 141 for a real Premium account on either platform; the Android
  WebView solving live (unit tests with a fake page only).
- Media3's priming handling on a device (`docs/spikes/manual.md`, 6).
- That a Like and history pings show up on music.youtube.com; playlist edits on a real playlist.

## Cast for YouTube Music

`core/handlers/remote_streams.rs` gives the renderer URLs for providers that resolve over the
network (`Provider::resolves_live` / `Provider::cached_stream`, `Downloads::resolve_remote_live`).
The receiver gets the direct googlevideo URL as `audio/mp4`. Metrolist and SimpMusic, the only
FOSS YouTube Music clients that cast, do the same.

- **Just-in-time URLs without blocking.** A load whose URL isn't cached shows the item buffering,
  fetches it (`Internal::RemoteStreamResolved`) and then loads it at the position it was asked for.
  The receiver holds only the current track and the next, and preloads 20 s before the end, so the
  next track's URL is fetched as soon as it becomes the next: minutes ahead, well inside the 6 h
  life. A cached URL with under 45 min left is fetched again.
- **Long pause.** Resuming after 10 min or more paused (or with the held URL running out) evicts
  and re-fetches both the current and the next URL, then reloads at the position. The phone may
  have changed networks, and the URLs are bound to its address.
- **Receiver failures.** The player's one retry evicts a live URL first, so the retry is the
  re-resolve; the second failure is the usual skip with its notice. `RendererFailed` never learns
  a format for a YouTube Music track: it evicts the URL, and the reconnect's reload fetches a new
  one. A YouTube Music track is never transcoded.
- **Explaining the address binding (Android).** `cast/CastFailures.kt`: a YouTube Music failure
  goes to the core (re-resolve once); a second failure before any YouTube Music item has played on
  that receiver is taken as an address mismatch, and casting ends with the explanation. The text
  depends on the phone's network: mobile data, VPN, or otherwise "same network, both IPv4 or both
  IPv6".
- **Headers.** The receiver gets the URL only (the Default Media Receiver can't send headers). The
  visionOS URL worked without its User-Agent in the spike's range tests. A Chromecast fetching a
  long track open-ended may hit the throttling measured in `docs/spikes/streams.md` (~2×
  realtime), so it still plays.
- All of it is in `:cast` or the core, so the FOSS build is unaffected.
- **Tests.** `tests/actor_ytm_cast.rs`, `CastFailuresTest`.
- **Needs a person (physical Chromecast):** a YouTube Music queue casting from Android on the home
  LAN; the next track still loading after the phone has slept for 10 min; resuming after a pause
  longer than 10 min; the explanation on mobile data and on a VPN; an IPv6-resolving phone with an
  IPv4 Chromecast (`docs/spikes/manual.md`, 4).

## The coordinator's YouTube Music analysis

`crates/hocket-coordinator/src/ytm.rs`, off unless `--analysis-ytm` (which needs the analysis
store).

- **On demand.** There's no library to walk, so the coordinator analyses only the YouTube Music
  tracks members asked for and missed (`AnalysisKey::ytm(videoId, 140)`, queued by video id,
  bounded, one at a time on a niced thread). It resolves every URL itself through the same client
  chain and never takes one from a device: a request carries only the video id, and googlevideo
  URLs are bound to the address that resolved them. A Premium session's 141 is never analysed, so
  the keys match what devices ask for. Failures back off (transient) or are remembered in a
  bounded set (permanent).
- **Priming.** The coordinator decodes with the desktop's decoder, which applies the MP4 edit list,
  and Media3 trims it on Android, so the correction is 0 everywhere. The record's source
  fingerprint is the duration only (devices know a YouTube Music track by duration, not size or
  suffix).
- **Signing it in.** Anonymous by default. `--analysis-ytm-cookies FILE` signs it in: the file
  holds a `Cookie:` header for `music.youtube.com` with `SAPISID`, optionally prefixed `Cookie:`,
  read once at start (`ytm::read_cookie_file`). Use a session of its own, not a device's. That
  covers uploads and tracks blocked in the coordinator's region.
- **Streams with its account: the TV app.** Signed in, the coordinator resolves through `TVHTML5`
  first (`ytm::clients::TV`, posing as yt-dlp's `tv_samsung`: 5.x, a Samsung Tizen user agent),
  with the session: the cookies, `Authorization: SAPISIDHASH …` (plus the `SAPISID1PHASH`/
  `SAPISID3PHASH` forms when the jar has the `__Secure-` cookies, as yt-dlp sends), `X-Origin` and
  the visitor data. Why that client, from yt-dlp's client matrix (Nov 2026): `tv_samsung` is first
  in both its signed-in and Premium defaults; the TV clients accept cookies and have no GVS PO
  token policy, so their URLs stream without one; the web clients need a GVS PO token unless the
  account is Premium, and minting one needs BotGuard in a browser; `tv` 7.x is avoided because some
  sessions get only DRM formats there (yt-dlp issue 12563); the no-JS clients don't take cookies.
  When the TV app refuses (login required, not a bot, no AAC, a 403 from googlevideo) the chain
  carries on anonymously, never sending the session there; anonymous, the TV app is the chain's
  last resort. A `JsHost` names the JS clients it serves (`JsHost::clients`): the platforms' hidden
  pages the web client, the coordinator the TV app.
- **The embedded solver.** `hocket-coordinator::ytm_js` runs the same vendored EJS as the
  platforms in QuickJS (`rquickjs` 0.14, quickjs-ng; a coordinator-only dependency). It fetches
  `iframe_api` for the player id and the main player (`player_ias.vflset/en_US/base.js`, whose
  `signatureTimestamp` goes into the `player` call), and solves `sig` and `n` per format; the first
  solve parses the player and keeps EJS's preprocessed form (live, that first solve took 11.6 s in
  a release build). Each solve runs in a fresh runtime on its own thread with a 1 GiB heap cap and
  a 2-minute deadline. No PO tokens server-side (no BotGuard), so the web client isn't offered and
  141 isn't reached (not needed: the key is 140). QuickJS and the 158 KB solver add 1.4 MiB to the
  stripped release binary.
- **Live check** (`HOCKET_LIVE_YTM=1 HOCKET_YTM_FORCE_WEB=1 cargo test --release -p
  hocket-coordinator --test ytm_live -- --ignored --nocapture`), 16 Nov 2026 from the dev host,
  anonymous: the player fetched and solved in QuickJS, the TV app's 140 URL resolved and fetched in
  two bounded ranges, analysed (369 s, 116.1 BPM). The signed-in TV path has not run live.
- **Tests.** `hocket-coordinator/tests/ytm_analysis.rs` (miss → queue by video id; the worker's
  own player call and ranged download from a fake googlevideo; signed in, the TV call with the
  session, signed and `n`-transformed by the embedded EJS, and the fallback to visionOS when the TV
  app refuses; the cookie file), `tests/ytm_js.rs` (EJS in QuickJS through `JsHost` against a
  synthetic preprocessed player).
- **Needs a person:** a signed-in coordinator analysing an upload or an account-only track through
  the TV app, and whether Google flags a session, or the TV client, used from a datacenter address.

## Books & podcasts (later)

Spoken content as a second kind of media. Open question first: with one source per install, it
needs either Audiobookshelf (or RSS) as the install's source, or a second, spoken-only source
beside the music one.

- **Section.** Books & Podcasts, holding Up Next, Reading, Inbox, Shows, Books and Finished.
- **Up Next.** Episodes only, a persistent backlog that syncs with the session. A finished episode
  is marked played and removed, and the next starts; a setting can stop after each episode.
- **Inbox and auto-add.** New episodes from subscribed shows land in the Inbox; per show, off by
  default, add them to the top or bottom of Up Next and download them.
- **Reading shelf.** Books in progress ("Ch 7 of 32 · 4h 12m left"), also on Home. A book plays
  through its chapters and never moves on to Up Next; at its end playback stops and offers the next
  book in the series.
- **Two player lanes.** Music, and Spoken (whichever book or Up Next item played last), each with
  its own position. The session document carries both, and handoff moves the active one.
- **Spoken player.** Resume position, chapters, speed, skip ±30s, a sleep timer that can run to
  the end of the chapter, mark finished. No shuffle, gapless, crossfade, AutoMix or normalisation.
- **Progress** is pushed to providers that track it (Audiobookshelf). The furthest position wins,
  unless it was deliberately reset.
- **Providers.** Audiobookshelf (books and podcasts), YouTube Music podcasts, built-in RSS.
- **Downloads** use pins. Auto-download and auto-delete are settings. The `kind` and
  `resume_position` track columns are already there.

## Later

- **Coordinator stream fallback.** Decide from real-world experience with how often extraction on
  the device breaks. In favour: the coordinator redeploys in minutes, faster than an app update,
  and a home coordinator has a residential IP. Against: it runs the same client code, and away
  from home it has to relay the audio over an authenticated range endpoint, using the home upload
  bandwidth. The coordinator already resolves YouTube Music for AutoMix, so adding this is small.
- **Desktop Opus decoder** (Symphonia has none), if AAC at 128k sounds poor.
- **Proxied Cast,** if direct URLs fail too often.

## Risks

- **InnerTube changes** will break playback from time to time. The client profiles live in one
  table (`ytm/clients.rs`) so they're easy to bump. Nothing else protects playback when YouTube
  changes.
- **Account flags.** Heavy library sync, or using a session from a datacenter IP, can flag a Google
  account. Poll slowly, never share one session between machines, and keep the coordinator's
  sign-in optional.
- **Signing in from desktop.** Google may block sign-in from Electron.
