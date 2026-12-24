# Hocket for Android

Kotlin + Jetpack Compose (Material 3 Expressive) + Media3, over the shared Rust core.

```
android/
  app/        Compose UI (package app.hocket)
  core/       the seam: UniFFI glue + typeshare types (generated), CoreHandle, CoreClient, FakeCore
  playback/   MediaSessionService, ExoPlayer backend bridge, Media3 session adapter, monitors
```

## Building

Requirements: JDK 17+, Android SDK with platform 37 (AGP installs it when licences are accepted),
NDK 27, Rust with the Android targets (`aarch64-linux-android`, `armv7-linux-androideabi`,
`x86_64-linux-android`), `typeshare-cli`.

```
scripts/gen-bindings.sh          # typeshare -> core/src/main/java/app/hocket/core/api/Generated.kt
                                 # uniffi-bindgen -> core/src/main/java/app/hocket/core/ffi/hocket_android.kt
scripts/build-android-core.sh    # cargo build (all ABIs in one go) -> core/src/main/jniLibs/<abi>/libhocket_android.so
cd android
./gradlew assembleDebug          # ANDROID_HOME=/path/to/sdk (or sdk.dir in local.properties)
./gradlew testDebugUnitTest      # JVM tests: JSON round-trips, client, lyrics cursor, fake core, Compose UI
./gradlew lint
./gradlew -Phocket.foss=true assembleRelease   # FOSS build: no Google Cast SDK (`:cast` left out)
```

`:cast` holds the Google Cast SDK (proprietary). The app includes it unless `-Phocket.foss=true`,
which compiles `app/src/foss` instead of `app/src/gms` (`CastSetup`): no Cast provider is installed
and the UI offers no Cast devices. A property rather than product flavours, so task names and APK
paths stay the same.

The generated Kotlin and the `.so` are gitignored; the build scripts produce them. Gradle 9.9 /
AGP 9.5 with the Kotlin Gradle plugin kept on (`android.builtInKotlin=false`) because the
serialization and Compose compiler plugins ride on it.

Without the native library (no `jniLibs` for the running ABI) a debuggable build runs against
`FakeCore` and a banner says so; a release build never falls back to fake data: `CoreHost.fatalError`
is set and the UI shows a fatal screen with a "reset app data" action (`FatalErrorScreen`).
`CoreHost.forceFake` selects the fake explicitly (UI tests).

## How bindings work

`crates/hocket-core/src/api.rs` is the schema. `typeshare` turns it into `Generated.kt`
(kotlinx.serialization types; adjacent tagging `{"type":"playNext","data":{...}}`, unit variants
`{"type":"play"}`; anonymous struct variants become `<Enum><Variant>Inner` classes with snake_case
fields, named structs are camelCase; `u32` is `UInt`, `#[serde(default)]` fields are nullable).
`HocketJson` is the one `Json` instance: `classDiscriminator = "type"`, `ignoreUnknownKeys`,
`encodeDefaults`, `explicitNulls = false`.

UniFFI generates `app.hocket.core.ffi.HocketCore` (JSON in/out, `EventListener` callback,
`initLogging`, `coreVersion`) from the compiled host cdylib. `NativeCore` wraps it as a `CoreHandle`
and probes library availability without throwing. `crates/hocket-android/src/fixtures.rs` writes
`core/src/test/resources/json-fixtures.json`; `JsonRoundTripTest` decodes and re-encodes every
fixture so serde/kotlinx drift fails a JVM test.

`Commands`/`Queries` are terse constructors over the generated `*Inner` payloads.

## Service and backend bridge

`PlaybackService` (a Media3 `MediaLibraryService`, `foregroundServiceType="mediaPlayback"`) owns
the one core for the process through `CoreHost`:

- `Event.Backend(BackendCommand)` -> `ExoBackend` -> ExoPlayer. `Load` is first acknowledged with
  `LoadApplied(load_id)` (the Cast renderer does the same): the core drops reports about items that
  arrive between a `Load` and its acknowledgement, since they were sent about what was loaded before.
  `Load` then builds a per-item media
  source through `DefaultMediaSourceFactory` over `CoreStreamDataSourceFactory` (each item carries its
  own headers) plus the gapless follow-up as a second playlist item; `SetNext` replaces everything after the current item; the transition is
  detected from `onMediaItemTransition(AUTO)`, reported as `Ended` (played item) then
  `TransitionedToNext`, and the played item removed. The player holds `C.WAKE_MODE_NETWORK` (wake +
  Wi-Fi lock) so streams keep going with the screen off. Errors a later `prepare()` can fix (the
  connection, a timeout, a 5xx from the server, a stuck player, a core stream handle that went away
  under the player) are retried with `prepare()` on a ~1 min backoff and reported non-fatal; while
  the device is offline the retry waits instead of spending attempts, and the network coming back
  (`NetworkMonitor` -> `ExoBackend.onConnectivityChanged`) retries at once; only when the attempts run
  out is the error fatal and the core's own retry/skip takes over. `Paused` is reported only when the
  player no longer means to play (`playWhenReady` false); a stall with it still set is `Buffering`,
  and the service never stops itself under a player that is buffering or recovering
  (`ExoBackend.isBusy`). `PreBuffer` prepares a
  second silent ExoPlayer at the requested position (`PreBufferReady` when READY); `DiscardPreBuffer`
  releases it. `gain_db` (boost included), the in-app EQ and the limiter run in the core's DSP
  chain inside the main player's audio sink (`MixProcessor`, direct JNI into `libhocket_android`,
  `crates/hocket-android/src/dsp.rs`), switching gain at a gapless join's first sample;
  `player.volume` is only the master volume. AutoMix transitions mix in the same processor (see
  `docs/automix.md` → Platforms → Android).
- Core streams: `CoreHost.start` sends `SetBackendCapabilities{core_stream}` ahead of `Start` on
  every core start (the core does not persist it), so the native core hands ExoPlayer
  `hocket-stream://<token>` sources instead of server URLs. `HocketStreamDataSource`
  (`BaseDataSource`, network) reads them through the core's blocking UniFFI calls
  (`streamOpen(url, offset, length)` / `streamRead(handle, ≤256 KiB)` / `streamClose`, on ExoPlayer's
  loader threads): a seek is a new open at the position; the core fetches from the server, caches a
  whole read and serves later plays and seeks from disk. An unknown/expired token is
  `ERROR_CODE_IO_FILE_NOT_FOUND`, never retried (`CoreStreamLoadErrorPolicy`), so the backend reports
  a fatal error and the core resolves a fresh token; a handle the core closed under the player (idle
  while the buffer was full) is retried with a fresh open at the same position, which the cache
  serves. The factory routes the `hocket-stream` scheme to
  it and everything else (`file:`, a direct server URL for the fake core) to `DefaultDataSource`; there
  is no `CacheDataSource` (the core caches). `NativeCore` implements the `CoreStreams` seam.
- Reports back: `Ready`, `Playing`, `Paused`, `Buffering`, `Position` every 750 ms while playing and
  on every seek/transition, `Ended`, `TransitionedToNext`, `Error`, `PreBufferReady`,
  `AudioFocusLost` (transient when Media3 suppresses rather than pauses; the core then leaves the
  player alone so it resumes when focus returns).
- `Event.MediaSession(state)` -> `MediaSessionBridge` -> `CoreSessionPlayer`, a `SimpleBasePlayer`
  whose state *is* the core's session state (metadata, extrapolated position from the stamp,
  shuffle/repeat, available commands from the customised action list). Custom buttons (love,
  shuffle, repeat, rate) are media button preferences. Controls map to
  `Command.MediaSessionCommand`. Notification, lockscreen, Bluetooth and headset controls come from
  Media3; the service `addSession`s the session in `onCreate` (the UI is not a Media3 controller, so
  `onGetSession` alone would never register it and no notification or foreground promotion would
  happen).
- Queue: `CoreSessionPlayer`'s playlist is the core's `QueueView` (`Event.QueueChanged`): the last 25
  history entries, the current one, playing next and upcoming, media ids `queue/<key>`, so Auto's
  queue view, Wear and the legacy `MediaSession.setQueue` show it. Picking an entry is
  `JumpToQueueItem`; moving an upcoming entry is `MoveQueueItem` (index into playing next + upcoming);
  removing is `RemoveQueueItems` (never the current entry); next/previous stay the core's. When the
  queue's current entry is not the session's track yet, the playlist is that one track.
- Library browsing: the session is a `MediaLibrarySession`, so Android Auto (the app declares
  `automotive_app_desc.xml`), Wear, Assistant and any `MediaBrowser` can browse and search the first
  server's library. `LibraryBrowser` answers from core queries: the root has Albums, Artists,
  Playlists and Genres (Auto's tabs, with grid/list content-style hints); an album or playlist lists
  its tracks, an artist or genre its albums; pages map to `Page`. Search is local only
  (`includeServer = false`). Ids (`MediaIds.kt`) are self-contained and URL-encoded
  (`album/<server>/<id>/<index>` and so on), so an id kept from an earlier connection still plays.
  Playing one sends what the UI would send: an album, artist, playlist or genre plays as that context
  (from the tapped track's index for a track inside one), a search result track via `PlayTracks`.
  Adding items is `PlayNext` (right after the current entry) or `PlayLater`; artists and genres are
  too broad to enqueue. Voice "play …" requests (`onAddMediaItems` with a search query) resolve to the
  best match, honouring `EXTRA_MEDIA_FOCUS`; an empty query resumes. Subscribed browsers hear about
  library changes (debounced 2 s). Browsers asking for the "recent" root get the session to resume
  (one playable `resume` item); the "suggested" root offers Shuffle loved songs and the albums played
  most recently (`shuffle/<server>/<kind>` ids play `QuickPlay` filter contexts).
- Playback resumption: Media3's `MediaButtonReceiver` is declared (`HocketMediaButtonReceiver`, which
  does not start the service when the last session had no track), guarded by a signature permission
  (`<applicationId>.permission.MEDIA_BUTTON`: the system's sends and the session's own PendingIntent
  pass, other apps cannot send to it). That makes Media3 serve System UI's recent root and start a
  stopped service for a play key; `onPlaybackResumption` answers with the core's persisted session as
  the `resume` item (cover as bytes, for the boot-time card), which plays as `MediaSessionAction.Play`.
  It is still explicit: the system only asks after the user pressed play. A service started by a
  media key holds the foreground with a silent deferred notification (`ForegroundHold`) until
  Media3's playback notification takes over, or lets go after 15 s when nothing plays, so a resume
  that does not play cannot trip the `startForegroundService` timeout.
- Ratings: `onSetRating` (Media3, and the legacy session's heart, since items carry a `HeartRating`)
  loves/unloves (heart, thumbs) or rates (stars, percentage, as stars of five) the current track or
  any library/queue id.
- Equalizers: `ExoBackend` broadcasts `ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION` for the main
  player's audio session when it first plays and `ACTION_CLOSE_…` on release (`AudioEffectSession`).
  Settings > Audio links to the device's equalizer panel for that session when one exists.
- Home-screen widget (`NowPlayingWidget`): cover, title, artist, the Connect device playing it, and
  previous / play-pause / next. `PlaybackService` pushes changes; the last state is kept in
  `hocket-widget` (excluded from backups) for redraws while the service is stopped. Buttons go to the
  non-exported `WidgetActionReceiver`: a session command to the running core, or a play key that
  starts the service (resumption) when it is stopped. Settings > Gestures & controls can pin it where
  the launcher supports that.
- `MainActivity` also declares `CATEGORY_APP_MUSIC`, so the system can open Hocket as the music app.
- "Allow control by other apps" (`media.externalControl`, device-local, off by default; Settings >
  Connect & devices) gates all of the above for apps that hold no permission for it: while off, `onConnect`
  accepts only the system's own controls (`ExternalControl`: this app, Media3's notification
  controller, and uids holding the privileged `MEDIA_CONTENT_CONTROL`: SystemUI, Bluetooth; before
  API 28 the platform's anonymous legacy controller too, since it cannot be identified) and apps the
  user gave notification access (watch companions, KDE Connect, Tasker: they can reach the session
  through its notification or `getActiveSessions` anyway), and every browse/search/add/custom
  request is checked again. Notification listeners come from the `enabled_notification_listeners`
  secure setting (as Media3 reads it), a package counting only for a uid that owns it; the bridge
  observes the setting, so revoking an app's access cuts it off like the toggle does. Turning it off
  strips already-connected apps of all commands and revokes their artwork access. `PlaybackService` mirrors the value in SharedPreferences (`hocket-media-control`,
  excluded from backups) so a controller connecting before the core's snapshot is judged by the
  last choice, not the default.
- Artwork for controllers: they cannot read the core's cache files, so browse and queue items carry
  `content://<package>.artwork/<size>/<coverArt>` URIs served by `ArtworkProvider`, which resolves
  them with `Query.Artwork` and opens the cached file read-only. It is exported (the controller opens
  the URI with its own identity) but only serves this app and packages the session accepted in
  `onConnect`.
- Remote output: while another Connect device plays, `CoreSessionPlayer` reports
  `DeviceInfo(PLAYBACK_TYPE_REMOTE, routingControllerId = "hocket-connect")` with that device's
  volume as the session's device volume (20 steps; fixed until it reports one), so the volume keys
  and the system volume panel drive it, and `ConnectRouteProvider` (a `MediaRoute2ProviderService`, API 30+) keeps a
  routing session with that id, named after the playing device. SystemUI pairs the two and shows the
  device on the media controls' output chip; the other devices are routes in the system output
  switcher, and picking one (or this phone) is a `HandoffTo`. `PlaybackService` feeds
  `ConnectRoutes` from `DevicesChanged`/`TransportChanged`/`MediaSession` and registers the app's
  MediaRouter2 discovery preference for `app.hocket.feature.CONNECT` (plus the Cast category, see
  Cast), which keeps the provider bound.
- Cast: the app installs `HocketCast` (`:cast`) as `CastDevices.provider` at startup. The service
  creates its controller (Default Media Receiver; the SDK's own media session and notification off),
  which publishes receivers to `CastDevices` (HandoffSheet's Cast group, scanning actively while the
  sheet is open) and adds the Cast category to the MediaRouter2 discovery preference, so receivers
  show in the system output switcher too. A session starting (here, from the output switcher, or
  resumed) silences and stops `ExoBackend`, sends `SetRenderer(name)` and routes backend commands to
  `CastRenderer` (previews stay on the phone); the core reloads the current item there with server
  URLs. The session's end routes them back and sends `SetRenderer(null)`: the core reloads it here,
  paused. `CastRenderer` keeps the receiver's queue at current + next, maps its status to reports
  (`CastStatus`), reloads transcodes at `timeOffset` to seek, drives the receiver's volume as the
  system volume (the session reports remote playback with volume while casting), and holds a wake
  and Wi-Fi lock while the receiver plays. A receiver that fails before anything played ends the
  session with a toast saying it can't reach the server.
- Launcher shortcuts (`AppShortcuts`, app module): Resume, Shuffle loved / all / offline songs and
  Search, up to four, chosen in Settings > Gestures & controls (an app preference). They are dynamic shortcuts
  to `MainActivity` whose intents carry a per-install token (`hocket-shortcuts`, excluded from
  backups): MainActivity is exported, so an intent without it only opens the app.
- Assistant: `MediaSearchActivity` handles `MEDIA_PLAY_FROM_SEARCH` (the discovery intent) with
  `LibraryBrowser.resolveSearch` and plays the match. Any app can send that intent, so it plays
  directly only with "Allow control by other apps" on; otherwise (or with no match) it opens search
  with the query.
- `NetworkMonitor` -> `SetNetworkState` (kind, metered, hashed SSID or transport id);
  `BatterySaverMonitor` -> `SetPowerSave` (the core applies `battery.autoEngage`).
- The app binds with `ACTION_BIND_CORE` (plus a per-process token, since the service is exported
  for Media3) only while some UI is started (`ForegroundBinder` on `ProcessLifecycleOwner`), with a
  plain `startService` (never `startForegroundService`: Media3 promotes the service itself once
  something plays). The service stops itself after five idle minutes with no UI bound, and goes
  when the task is swiped away while idle. `HocketApp` keeps one `CoreClient` for the process, over a
  `RestartableCore` that follows the delivered handle while `CoreHost` still runs it. Reopening the
  app after the idle stop shows the last screen at once: commands are held and queries wait until
  the next core has its sign-in, and the loading screen only shows if that takes over 10 s.
- A core never opens on the main thread: `CoreHost.acquire` hands out a prewarmed core or a
  `DeferredCore` that opens on a worker thread.
- `CoreHost` owns the core's lifetime: `Started` (once per core) triggers the one keystore
  credential replay (`AddServer` per stored login); `RequestSnapshot` re-emits state as `Snapshot`
  and never replays. A setup login is stored only once the core reports the server reachable with
  it, dropped on an auth error, and removed before `RemoveServer` on sign-out. Shutdown flushes the
  core on a worker thread (`NativeCore.close` blocks for the flush, bounded).

`CoreClient.query` fails soft: a query the core cannot answer (shut down, freed, the dead core)
returns `null` instead of throwing into a composition coroutine; every caller already treats a
missing result as "nothing". `CoreClient` folds events into `StateFlow`s per snapshot piece, extrapolates position (a 60 Hz
`WhileSubscribed` ticker that runs only while a screen collecting it is resumed), keeps keyed page
caches for tracks/albums/artists/playlist tracks (invalidated on `LibraryChanged`) and holds the
id-keyed selection with select-all as a predicate.

## Settings keys, action ids and app-only preferences

The app reads and writes only the core registry's keys (`app.hocket.core.SettingKeys`, mirroring
`crates/hocket-core/src/settings/registry.rs`): `display.theme`, `display.accent` (null or
`#RRGGBB`), `display.dynamicColour`, `display.animatedBackground`, `battery.{level,autoLevel,custom,autoEngage}`,
`lyrics.external.enabled`, `ratings.loveBridge.{enabled,threshold}`, `queue.savedCap`,
`transcoding.profiles` (one map keyed `default` / `cellular` / `<networkId>`), `sync.enabled`,
`connect.{coordinatorUrl,lanDiscovery}`, `actions.order.{contextMenu,sidebar,mediaSession}`, ….
The core refuses unknown keys, so app-only choices (the ordered navigation items) live in DataStore
(`app.hocket.AppPrefs`). Action descriptors from `Query.Actions` carry the registry's canonical ids
(`app.hocket.core.ActionIds`: `play`, `playShuffled`, `playNext`, `rate0`…`rate5`, `love`,
`unlove`, `download`, `unpin`, `goToAlbum`, …); ui-handled ids (`addToPlaylist`, `rate`,
`goToAlbum`, `goToArtist`, `sleepTimer`, `navigate*`) produce no core command and the sheet or
toolbar performs them. `FakeCore` serves the same keys and ids.

## Credentials

The core persists server metadata only. `playback/ServerCredentialStore` keeps the password
AES/GCM-encrypted with an Android Keystore key (`KeystoreCredentialStore`); `CoreHost` replays
`SignIn` for the stored login of the core's one account once `Started` arrives on each core start,
prunes logins of any other account on `AccountChanged` (all of them once signed out), and `AppRoot`
shows the shell only when an account is known *and* a login is stored (otherwise the setup
screen). Passwords never reach logs or `toString`.

## The real core on the JVM

`app/src/test/java/app/hocket/realcore/RealCoreEndToEndTest` loads the host build of the core
(`CARGO_TARGET_DIR=target-connect cargo build -p hocket-android` →
`target-connect/debug/libhocket_android.so`, or `HOCKET_HOST_LIB`) through JNA using UniFFI's
`uniffi.component.hocket_android.libraryOverride`, and drives `NativeCore` against
`FakeNavidrome` — an in-process HTTP server on `ServerSocket` serving the core's own Subsonic
fixtures (ping 0.63.1, extensions, getArtists, getAlbumList2/search3 paged, playlists, genres,
scan status, PNG cover art, WAV streams, lyrics, setRating/star/scrobble, 404 `/auth/login`). It
covers AddServer → probe → sync → albums/tracks in the mirror → artwork cached → PlayContext →
`Backend.Load` → Ready/Playing/Position/Ended reports advancing the queue → SetRating reaching the
server → Undo (compare-and-swap) reverting it; credential replay on restart; the wrong-password
Auth error; and a track played through `HocketStreamDataSource` (open, read, a seek as a new open at
an offset, close) with the second play and the seek making no stream request to the server.
`RealServerTest` (only with `HOCKET_TEST_URL/USER/PASS` in the environment) does login, sync, Tally's
syllable lyrics and a streamed read with a ranged re-open against a real Navidrome. The test runs at Robolectric SDK 32 because the UniFFI glue's `SystemCleaner` path on
33+ needs `jdk.internal.ref`, which the JDK does not export. It is skipped when the host `.so` is
absent.

## Screenshots

The screenshot tests are opt-in Robolectric tests: they write PNGs only when told where, and
are skipped otherwise. Pass the settings as environment variables to Gradle (the tests also read
the `-Dhocket.…` system properties named below, but Gradle does not forward `-D` from its own
command line to the test JVM, so the environment is the way that works):

- `HOCKET_SCREENSHOT_DIR` (`hocket.screenshotDir`): where to write them. Without it every
  screenshot test is skipped.
- `HOCKET_SCREENSHOT_ONLY` (`hocket.screenshotOnly`): `AppScreenshotTest` writes only the shots
  whose names contain one of these comma-separated parts, e.g. `04-player,11-queue`.
- `HOCKET_COVERS`: a folder of cover images for the immersive tests (`ImmersiveScreenshotTest`,
  `ImmersiveMotionScreenshotTest`), handed to the fake library's albums in name order. The desktop's
  equivalent is `HOCKET_FAKE_COVERS`.
- `HOCKET_HOST_LIB`: the host build of the core (`cargo build -p hocket-android` →
  `target/debug/libhocket_android.so`): the immersive tests classify covers with the real core.
- `HOCKET_SCREENSHOT_THEME`: `light` renders the immersive tests in light mode (dark otherwise;
  `AppScreenshotTest` shoots both themes itself).

```
HOCKET_SCREENSHOT_DIR=/tmp/shots HOCKET_SCREENSHOT_ONLY=04-player,11-queue \
  ./gradlew :app:testDebugUnitTest --tests '*AppScreenshotTest*' --rerun
HOCKET_SCREENSHOT_DIR=/tmp/shots HOCKET_COVERS=/path/to/covers \
  HOCKET_HOST_LIB=$PWD/../target/debug/libhocket_android.so \
  ./gradlew :app:testDebugUnitTest --tests '*ImmersiveMotionScreenshotTest*' --rerun
```

## Icons

Icons are Material Symbols (rounded), the same glyphs as desktop, generated into
`ui/icons/HocketIcons.kt` by `scripts/gen-android-icons.mjs` (from desktop's
`@iconify-json/material-symbols` dev dependency, so `pnpm install` in `desktop/` first). The object
mirrors androidx's `Icons` layout: `HocketIcons.Filled.Home`, `HocketIcons.Outlined.Home`,
`HocketIcons.AutoMirrored.Filled.ArrowBack`. To add one, map its Compose-style name to a Material
Symbols name in the script, list it under its group, and re-run; the output is committed.

## Gesture and motion conventions

- Anything the finger drives settles with a spring (`ui/theme/Motion.kt`): low-bouncy for the
  sheet and swipes, medium-bouncy for snaps, no-bounce for values that must not overshoot.
- Bounce answers a touch. Pressed controls, cards and tiles dip and spring back past full size
  (`Modifier.pressScale`, `ui/theme/PressScale.kt`), a held Library tile's badge morphs towards a
  circle (`ui/theme/MorphShape.kt`), loving pops the heart with a ring (`LoveBurst`), and an
  opened page's cover lands a touch past its slot. What happens without a touch (page pushes and
  pops, track changes, lists loading) stays calm, and so do surfaces that move content.
- Pull down on Home or the Library to sync the library now (`SyncRefreshBox`), with the expressive
  loading indicator.
- Now-playing sheet: `AnchoredDraggable` with a velocity-aware fling, scrim, corners morphing from
  pill to square, the artwork scaling from the 48 dp thumbnail to the hero; predictive back drags
  it down with the gesture.
- Page navigation (`ui/nav/Transitions.kt`): page pushes and pops use a side-by-side camera pan
  separated by a narrow gap with a gentle fade (~260 ms). Predictive back scrubs that reverse pan
  in the same fixed spatial direction (left-to-right in LTR, mirrored in RTL) regardless of which
  edge the swipe started from, using a responsive ease-out curve (~230 ms). Destinations launched
  from the Account sheet (Settings, Account & server) expand upward from the sheet footprint with
  rounded top corners and collapse back downward on pop or predictive back (~210 ms), while
  sub-pages inside Settings pan horizontally. Bar switches stay a short fade-through. Album,
  artist and playlist covers fly from the list into the detail header (landing on a crisp spring)
  and back again on pop on the pan's own curve (`ui/nav/SharedArtwork.kt`, after Navic). The
  Library's Albums tile fans the same Recent covers as the albums page and those three fly into
  that row. Reduced motion makes it a crossfade. Holding the
  bottom bar does nothing special: it is edited from Settings > Appearance.
- Mini player: tap to expand, swipe left/right to skip with resistance past the threshold, a thin
  wavy progress line.
- Hero artwork: horizontal swipe to skip (springs back); long-press toggles a whole-app dynamic
  colour preview from the artwork. The sheet content is themed from the artwork while open.
- Play/pause morphs between `MaterialShapes.Cookie9Sided` and `Square`; the seek bar is a
  `LinearWavyProgressIndicator` whose wave flattens while dragging, with a time bubble.
- Haptics: `GestureThresholdActivate` on drag start, `SegmentFrequentTick` on reorder,
  `Confirm` on a completed skip, `LongPress` on entering selection mode.
- Lists: long-press enters selection mode, the actions come from `Query.Actions(contextMenu, …)`
  in an expressive `HorizontalFloatingToolbar`; drag handles reorder (playlists, queue); swipe
  removes from the queue or the stash by default (undo from the core's toast).
- Lyrics: syllable gradient sweep per syllable driven by `withFrameNanos` and `LyricsCursor`,
  30 fps with battery saver's lighter lyrics (whole lines at ~12 fps with simple lyrics), stopped
  when not visible; AGSL warp background on Android 13+, static
  blurred still otherwise or when battery saver / "animated background off" applies. Holding a line
  (`LyricsShareDialog`) opens a swipeable bottom drawer with a share card emerging from the held
  line over a fading scrim: album art, title and artist at the top, the chosen lines (up to six) on the blurred artwork
  (or the artwork's colour), the brand lockup in one light colour at the bottom (`ui/brand`: the
  bare wave and the Unbounded word mark, docs/brand.md); alignment and square / tall
  shape. When exporting, the card is recorded into a `GraphicsLayer` at 1080 px wide
  and exported as a PNG: Share through
  `ShareFileProvider` (`cache/shared/`, never exported, a read grant per intent), Save to
  Pictures/Hocket (MediaStore, Android 10+) or to a picked document before that. Swiping the drawer
  down dismisses it cleanly; closing via Close, back or the scrim returns the card to the held line
  only if that line is still visibly on screen and selected (otherwise the drawer slides and fades
  out); reduced motion makes it appear and go at once.
- Touch targets are at least 48 dp; every interactive element has a content description; strings
  live in `res/values/strings.xml`.

## Accessibility

- TalkBack: list rows are ONE item ("Tally, twenty one pilots, 3:32, loved", state "playing") with
  the row menu as custom actions (play next, add to queue, go to album/artist via
  `LocalDetailNavigator`, download, rate, more); queue rows add remove / move up / move down, the
  alternatives to the swipe and the drag handle. Icons inside rows carry no description of their
  own. Every gesture has an action: the mini player's skip swipe (next/previous-track actions), the
  sheet drag (expand / collapse / dismiss on `nowPlaying.sheet`, plus the collapse button and back),
  the artwork swipe and long-press, reordering.
- The mini player (collapsed) and the page title (expanded) are polite live regions whose text
  changes once per track: a track change is announced once, position never is. Exactly one of the
  two is in the tree; while the full player covers the screen the page and navigation behind it are
  removed from the tree (`clearAndSetSemantics`).
- Adjustable controls speak values, not percentages: the seek bar ("1 minute 32 seconds of 3 minutes
  32 seconds", whole-second range, `setProgress` seeks), the rating ("3 of 5 stars", one node,
  steps of one star), sliders (`LabelledSlider`: a 48 dp slot owns the semantics) and EQ bands.
- Lyrics: one labelled container; lines are items with "current line" / "background vocal" states
  and "Share lyrics" as their long-click action; nothing is a live region.
- Reduced motion: `LocalReducedMotion` (provided by `HocketTheme`) follows the animator duration
  scale, which "Remove animations" sets to 0. Frame-driven motion honours it: the syllable sweep
  becomes a static highlight of the lit line, no depth-of-field blur or line scaling, jump scrolling,
  a still AGSL background, flat wavy progress lines. (Compose's own animations follow the scale
  anyway.)
- Contrast: `ArtworkColors.accessible` nudges every text/on-colour pair of an artwork scheme to WCAG
  AA (4.5:1; 3:1 for the outline), moving a container when even white/black text cannot reach it;
  the lyrics scrim is computed from the artwork texture's brightest pixel (`LyricsContrast`).
- Large fonts and display size: the mini player grows with the font (`miniPlayerHeight`), the
  player tabs scroll above 1.3x, transport and album header reflow on narrow screens, and option sets
  use `ChoiceRow` (wraps; `ButtonGroup` with an empty overflow hid options).
- Tests: `ui/a11y/A11yChecks` runs ATF's checks (labels, 48 dp touch area and 24 dp visible target,
  redundant "button", duplicate bounds) over the Compose semantics tree of every window, plus layout
  checks (clipped/squeezed controls, cut-off text, overlaps). ATF itself (`enableAccessibilityChecks`)
  is not used: under Robolectric it only sees the View tree, never Compose's virtual nodes.
  `LargeFontLayoutTest` runs at font scale 2.0 on a 320 dp wide screen.
