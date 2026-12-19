# Hocket — design notes

A Navidrome client for Android and desktop. Multi-device playback that keeps working when the network doesn't.

Hocket — a medieval technique where one melody is split between two or more voices, each supplying alternate notes. The line is continuous; no single performer plays all of it.


## The shape of it  
*Status: decided*

One source holds the music: a Navidrome server or a YouTube Music account. Several devices can play it, exactly one at a time, while the others watch, control, and can take over. A coordinator ties them together across networks, and on a LAN they find each other without one.

> Figure: Solid: audio, always server to player, never proxied through another device. Dashed: session state, over the LAN or through the coordinator, or nowhere at all.


### Three principles everything follows from

- **The session document is the unit of state.** Queue, context, cursor, history, shuffle order, and saved snapshots are one small serialisable thing. Sync, undo, and saved queues are all operations on it.
- **The coordinator is transport and replica, never authority.** Every device holds a complete session locally. A device alone is a session with one participant.
- **Platform code lives behind two seams.** `PlaybackBackend` and `MediaSessionAdapter`. Everything above is shared, everything below is thin.


## Shared core  
*Status: decided*

A **Rust core** with generated bindings: UniFFI for Kotlin, napi-rs for Node. The argument that settles it is the coordinator, which becomes a fourth build target of the same crate rather than a second implementation that drifts.

> Figure: The DSP sits in the core deliberately: the same biquads run on both platforms, so an EQ preset can't sound different on the phone than on the laptop.

The core is an actor. Commands in, events out, nothing reaching into its state synchronously. Both platforms get the same shape — Android's playback service and Electron's main process each own an instance and forward events to the UI. It also makes the Connect state machine testable against a fake clock.


### How it gets tested

Deterministic simulation. The core exposes a harness with a virtual clock and an in-memory network that can partition, delay, drop and reorder on command. Randomised multi-device scenarios run with invariants asserted throughout: never two transport owners, revisions monotonic, no scrobble lost or duplicated, queue reducer total. Property tests on the reducer itself. This is the highest-value testing investment in the project.


### Wire format and migrations

- JSON over WebSocket, Rust types as schema authority, TypeScript generated from them. Being able to read the protocol in a log is worth more than the bytes saved.
- Session documents carry a schema version; the handshake negotiates a minimum common protocol and refuses below a hard floor. **Older devices must round-trip unknown fields untouched**, or a stale device silently strips new state every time it writes.
- Forward-only numbered migrations locally. The mirror is a cache, so a failed migration can drop and re-sync; downloads, outbox, saved queues and settings are not rebuildable and get real migrations plus a backup.
- No network telemetry. Local crash logs with a copy-diagnostics action. *(Since: with developer mode on, a bundle can also collect the Connect room's state and the other devices' bundles over Connect. Each device answers only while its own developer mode is on. The hosted coordinator adds its version, and its whole process log only for its owner: the accounts its operator names with `--diagnostics-user`. Nothing goes anywhere but the user's own devices. Only the owner's devices can save a report — a note, the bundle, screenshots and a screen recording — on that coordinator from the diagnostics page; see `docs/reports.md`.)*
- **Developer profiles (Android).** With developer mode on (global, not per profile), a shake or Ctrl+Shift+D opens a developer menu over any screen, setup, loading and the fatal screen included: profiles, log export, diagnostics, restart. A profile is a whole set of app data — core database, logins, settings, downloads, caches, logs, device id — so a new one starts as a fresh install and joins Connect as a new device. Nothing in the app or the core knows about profiles: the app's data dir is swapped on disk at process start (`profiles/ProfileStore.kt`), before anything opens a file, by renaming the old profile's entries out to `hocket-profiles/<id>/` and the new one's in, resumable after a crash at any step. Switching, resetting the running profile and duplicating restart the process. A duplicate copies everything but the stream cache and the device id, with the core shut down so its database is copied whole. The default profile can't be deleted, and turning developer mode off returns to it.
- Strings externalised from the first commit.


## Server baseline  
*Status: decided*

**One account per install.** Setup asks *Where's your music?* and takes one source: a Navidrome server, or a YouTube Music account (signed in with Google, or without an account). The install stays on it until the user logs out. The core holds one `Account` and one provider. `SignIn` while signed in is accepted only for the same account, to re-authenticate after a changed password or expired cookies, and keeps its data; a different account is refused. There is no Hocket identity on top: the account is the source's own login, and it is also what puts devices in the same Connect room.

Writes go where the account lives: Navidrome to the server, signed-in YouTube Music to YouTube Music. Without a YouTube Music account, stars, likes, ratings and saved items stay in the local database and don't sync. Setup's opt-in *Personalise recommendations* sends finished plays to YouTube Music under an anonymous id kept on the device, so its Home recommends from them; nothing else is written.

**Logout wipes the account.** Everything kept for it goes: the mirror, outbox, history, pins and downloaded files, the stream, image, lyrics and metadata caches, AutoMix records, saved queues, stash and session state. Device settings and the coordinator address and join key stay. The confirmation says how many downloaded songs will be deleted (and their size), and how many changes, plays included, haven't reached the server and will be lost. Using another account means logging out first.

**Navidrome 0.63.0 is the minimum.** Sidecar lyrics landed in 0.63, `sonicSimilarity` in 0.62, and 0.63 also made full-library sync via `search3` flat at every offset. Setting the floor there collapses most of the capability matrix into "assume it's there".

| Concern | Decision |
|---|---|
| Capabilities | Probe `getOpenSubsonicExtensions` plus a native-API ping on connect, store a capability set per server as a first-class record. Never feature-detect by attempting an action and catching failure. |
| Auth | Token+salt today, which means retaining the password in the platform keystore. `apiKeyAuthentication` is tracked by Navidrome but has no implementation yet; the probe lights it up when it lands, and then the password can be discarded. Never plaintext, never the `jwt` parameter. |
| Coordinator auth | A device with the coordinator's join key proves it; a Navidrome device without one presents its token and salt, which the coordinator checks with one `ping` to the server it was started with and then drops. It never stores credentials. See Connect. |
| Transcoding | Client is authoritative about what it can play. Use the OpenSubsonic transcoding extension where advertised, otherwise explicit `format` and `maxBitRate`. Profiles vary per network. Document that server-side player profiles should be left permissive. |
| Smart playlists | Rules can only be changed by editing the .nsp file or through the native API, and a smart playlist's track list is read-only — so no drag-reorder or manual add in the UI for one. |
| Native API | Undocumented and unstable; Feishin reverse-engineered it and an official rewrite is planned. Keep native-API writes behind a capability flag and don't depend on them. |
| Server id | `server_id` on every entity table and in every queue, outbox, download and snapshot reference, and in download and cache paths. With one account per install it is always that account's. |
| Households | Sessions are strictly per account: a Navidrome user on a server, or a YouTube Music channel. Everyone using YouTube Music without an account on one coordinator shares one room. |


## Queue model  
*Status: decided (redesigned 2026-11)*

The queue is **one flat list with a pointer**. There are no queue modes. Next and Previous move the pointer one place along the list; tapping a song N rows away moves it N places. Navigation never adds, removes or reorders anything — only edits do (adding, dragging, removing, shuffle, starting something new). So pressing Next X times then Previous X times always lands back on the same song, and after tapping a song X rows down, Previous X times returns to where you were. The only exceptions are the ends of the list and the "Previous restarts the song after 3 s" rule (a restart is not a step; the step itself still mirrors Next exactly).

Everything behind the pointer is history; nothing is consumed. Playing a song you queued does not remove it — it stays where it is and Previous reaches it again.

### Items

Each list entry carries a stable key (all ops name entries by key, never by index, so trimming and concurrent edits don't misdirect), the track, and three flags:

- **`added`** — the user put it there (Play next, Add to queue, Play later). Never changes. Drives a small queue icon in the UI when the entry is outside the "Next in queue" group.
- **`queued`** — the entry is in the "Next in queue" group. The group is the contiguous run of `queued` entries directly after the current song. Because group membership is just a flag that rides with the entry, Next/Previous keep it consistent: play A (queued), press Previous, and A is back at the head of the group.
- **`settled`** — its place is settled: the user dragged it there, or AutoMix's order chose it to follow the entry before it (`docs/automix.md` → *Order*). AutoMix never moves it or passes it over. Rides with the entry; a shuffle clears it (turning shuffle off keeps it). Not shown in the UI.

Autoplay entries are appended at the end, flagged as autoplay and not `added`.

### Actions

The meaning of each action is fixed; the **Queue section** setting (on by default) only decides which appear.

| Action | Effect | Setting off | Setting on |
|---|---|---|---|
| Play next | Directly after the current song (ahead of the group), `queued` | shown | shown |
| Add to queue | End of the "Next in queue" group, `queued` | hidden | shown |
| Play later | End of the whole list, not `queued` | shown | shown |

With the setting off no new group is ever started: Play next inserts after current, unflagged but `added`, so normally there is no group and the list is exactly the flat list. If a group already exists (started by a Connect peer that has the setting on, or before the setting was turned off), it is still shown, and Play next joins it at its head rather than splitting it from the current song, so the group stays contiguous with current. The flag is decided by the sending device and carried in the op, so every replica agrees.

Play next / Add to queue on a song that is already ahead of the pointer **moves** it; on a song in history it inserts a copy, so history is never rewritten.

### The "Next in queue" group

- Shown as its own section with a count, a **Stash** button and a **Clear** button.
- Entries inside it carry no per-row marker (the heading says it). `added` entries outside it show the queue icon.
- Dragging decides membership by drop zone: dropping above the "Next from" heading puts the entry in the group, below takes it out. The move op carries the target position *and* an explicit `in_group` flag, so every replica applies the same result without re-deriving it from neighbours. Nothing can be dropped above Now playing.
- Dragging every entry out removes the heading; the next Add to queue starts a new group right after the current song.
- Dropping songs from the library onto a queue slot is one op, **insert tracks**: the songs (or queue entries, moved or copied as for Play next) go directly after a named entry, in or out of the group, placed exactly like a drag (`after` + `in_group`, clamped the same way). It takes any number of songs at once.

### Starting something new

Playing a new album, playlist, etc. **replaces the whole list** (group included). The outgoing list is auto-saved as a saved queue (see below), so it can be restored.

### Shuffle and repeat

- Shuffle reorders only the entries after the "Next in queue" group; the group and history stay put. Turning shuffle off restores the original order, with added entries back where they were added (each entry remembers its unshuffled position).
- Repeat all wraps Next from the last entry to the first, and Previous from the first to the last. It loops the whole list, so added songs replay.
- Repeat one repeats only on natural track end; Next/Previous still step.

### Limits

The whole session document travels as one Connect frame (joining, resyncing, undo's whole-document replace), so every list in it is bounded. These are **protocol constants**, not settings: every replica and the coordinator must trim at the same place or Previous at the boundary would diverge between devices.

| Limit | Value |
|---|---|
| History (entries behind the pointer) | 5,000, trimmed from the oldest end |
| Whole list (history + current + upcoming) | 10,000. Past it the oldest history goes first, then the far end of the list. A context longer than that (a huge playlist, "all songs") plays a 10,000-track window: up to 5,000 before the chosen track and the rest after it. Ops are cut to the same bound before they are sent. |
| Saved queues | 50 unpinned in the document and a 512 KiB budget for all snapshots, pinned included (see Saved queues) |
| Connect frame | 8 MiB. A document at every cap above, with real key and id lengths and every entry marked offline, is about 4 MiB (asserted by a test). |

The queue view is windowed in both directions around the pointer, so long histories cost the same as long upcoming lists; the UI pages in more rows on scroll.

### Sync

The reducer is shared by every Connect replica and the coordinator, so it stays deterministic and keyed. The wire protocol version is bumped; a peer on the old queue model can't join a session on the new one. No migration of old session documents — they are dropped.



## Saved queues  
*Status: decided*

Playing something new replaces the queue and the old one is kept. Snapshotting derived state costs a few hundred bytes rather than a track list copy.

| Rule | Behaviour |
|---|---|
| Auto-save | On context replacement. Skips trivial queues: single tracks, contexts never played from. |
| Finished | A queue that has played out (nothing of its context left to come and its last track within 5 s of the end, or autoplay or songs added after it took over) isn't kept when something replaces it, and its existing entry goes too (buried, like a delete). The device that replaces it decides, from its position and the track's length, and the op carries the verdict so every replica agrees. Pinned queues stay. Queues of an album, playlist, artist, genre or filter only: an ad-hoc queue (a search result, a selection) may be the only copy of its track list, so it is saved as usual. Leaving part way through the last track keeps the queue. |
| Cap | The document keeps up to 50 unpinned (a protocol constant, so every replica evicts alike). The setting (default 10, 0–50) decides how many of the most recent are shown; zero shows only pinned queues. |
| Eviction | Least recently interacted with, where interaction means played from or restored. |
| Expiry | Unpinned entries drop after 30 days regardless of position. |
| Dedupe | Keyed on context identity, so replaying an album bumps one entry rather than adding three. |
| Pinned | Never expire and don't count toward the cap. Evicted only if the pinned queues alone exceed the byte budget (least recently used first), which keeps the document under the frame limit. |
| Restore | Includes history and playback position, so you land mid-track with your back button intact. |
| Pin the playing queue | The Queues page's playing-queue card has a Pin toggle (`PinCurrentQueue`): pinning saves the queue first if it has no entry yet. The queue view carries `savedQueueId`, the entry holding the playing context, so the UIs know whether it is pinned. |
| Clear | Recent's header has Clear (`ClearSavedQueues`): it removes every unpinned entry at once, without asking; undo brings them back. |
| Last queue | Holding the queue button or the queue switcher (Android: either half of the player's queue split button; desktop: the player bar's and the fullscreen pill's queue toggles and the queue selector) restores the most recently played saved queue other than the playing one. |
| Album resume | An album has no resume record of its own: its page offers Resume while the album has a shown saved queue that isn't finished (nothing of the album left to come and its last track within 5 s of the end, or autoplay took over). While the album is the playing queue, the live queue is read instead. Resume restores that queue as it was, edits, shuffle and position included; Start over and deleting the queue forget the album's place. The `playback.resumeAlbums` switch hides it all. |
| Sync | A last-write-wins set keyed on context identity; pin state rides along as another LWW field. |
| Size | Most reference their context by ID. Ad-hoc contexts — a search result, an arbitrary selection — store the track list, so cap on total bytes (512 KiB, a protocol constant). A snapshot keeps the latest 200 history entries and at most 1,000 entries in all; past that it stores only the current entry and rebuilds the rest from the context on restore (shuffled again if it was shuffled). |

Surfaced in the queue view's selector (the queue's name drops down the recent and pinned queues to restore) and in the side panel's Recent queues drill-in, with a save-as-playlist action writing through `updatePlaylist`.


## Global undo  
*Status: decided*

Every mutating action is a command object with an inverse, registered alongside its label in the action registry. Undo then works for features not yet written, which is the real reason to do it.

| Tier | Covers | Mechanism |
|---|---|---|
| Session state | Queue ops, context replacement, reorder, shuffle toggle, clear | Snapshot. Instant, always undoable, shared across devices in the session. |
| Remote mutations | Ratings, loves, playlist add / remove / reorder / sort, playlist renames (a folder rename or move is one entry) | Still in the outbox: cancel. Already sent: inverse from per-item prior state, run through the job queue. Device-local. |
| Confirm instead | Playlist deletion, download deletion, config restore | Dialog, no stack entry. No faithful inverse means no stack entry. |

- **Selection is metadata, not an entry.** Each command snapshots the selection it acted on and restores it on undo. A large selection destroyed by something non-undoable gets its own "Selection cleared · Restore" toast instead.
- **Inverses compare-and-swap.** Check the current value still matches what the command set, skip if not, and report honestly: undid 487 of 500, 13 changed elsewhere.
- Coalesce rapid repeats — dragging a rating, nudging a track, holding a key.
- Redo on Ctrl+Shift+Z and Ctrl+Y; a new action clears the redo stack.
- Focus in a text field means Ctrl+Z belongs to the field.
- Bounded by total bytes, not entry count. Entries stamped with the originating device so shared undo can't revert another device's deliberate action.
- Android has no Ctrl+Z, so the stack needs a history sheet — shares a panel with Recent queues.
- Undo on accidental queue replacement carries the outgoing track's position, or you land in the right place with the track restarted.


## Connect  
*Status: decided*


### Split authority

The session document owns queue, context, history, shuffle, repeat and snapshots. The device currently playing owns transport: position, playing or paused, buffering. Mutations are ops against a monotonic revision, applied optimistically and rolled back on rejection, so two people hitting next produces one skip.

Position is never broadcast on a timer. Send `(position, takenAt, rate, isPlaying)` and let receivers extrapolate, with clock offset estimated from the minimum round-trip sample. The lyric renderers consume this same extrapolated position, so lyrics stay correct when audio is playing elsewhere.


### Volume

The volume control always controls the speaker that's playing.

- **Each device owns its own volume** (level and mute). The playing device's rides on its transport stamps, so every other device's control shows it, labelled with its name on desktop ("Volume – Pixel 8") and in the phone's Connect sheet. Moving any control while another device plays sends that device a `SetVolume`; when nobody plays, a control sets its own device's volume, ready for next time.
- **Handoff keeps each device's level.** Moving from headphones on the phone to the desk speaker plays at the level last used on the speaker. Mute remembers the level from before it, per device.
- **On the phone the volume is the system music volume**, with no second volume inside the app: the keys, the system slider and the in-app slider are one thing, and changing it any other way (another app, a headset) shows on every other device. While another device plays, the phone's volume keys and the volume slider in its system media controls drive that device, and the system volume panel names it. The Pebble's volume buttons drive whichever device is playing.
- **On desktop the slider is the app's own volume**, separate from the computer's, on a dB scale (−50 dB to 0, tapering to silence) so equal steps sound equal.


### Discovery and tiers

> Figure: Any client can perform the coordinator role, so the hosted server is a headless build of code that already ships in the desktop app. mDNS covers the LAN; the remote case is a coordinator address, typed or set by a join link, with the last-known address tried first.

The coordinator is a device setting, not part of the account: Settings → Connect → Coordinator holds its address (`SetCoordinatorUrl`) and its join key. A join link, `hocket://coordinator?url=…&key=…`, sets both (`SetCoordinatorJoin`); it can be pasted, opened from outside the app, or on the phone scanned as a QR code. Both apps ask "Use this coordinator?" before they apply a link opened from outside, naming its address (on the desktop a cold start from one asks once the app shows); links pasted or scanned in Settings apply at once. A different address forgets the key. Logout keeps both.


### Rooms and admission

A room is one account's devices, and its scope is the account: `scope_key(url, user)` for a Navidrome login, `ytm|<channelId>` for a signed-in YouTube Music account, `ytm|anon` without one. Every anonymous device holding one coordinator's join key shares that room, an accepted trade-off.

- **The handshake is a mutual HMAC over nonces, keyed by the room's PSK** (`connect/auth.rs`). The joiner sends nothing but a nonce until the leader has proved it knows the PSK, and roles and scope are bound into every MAC, so a proof can't be replayed into another room. On the LAN (plain `ws://`) both sides also bind an ephemeral X25519 key into the MACs, and every frame after the handshake is sealed (`connect/channel.rs`).
- **Two PSKs.** A Navidrome login stretches its scope and password (`derive_lan_key`), so the account's devices find each other on the LAN with nothing to set up. A join key gives HKDF(joinKey, scope) (`join_psk`): the hosted coordinator's room key, and the LAN key for YouTube Music, which has no shared password. A YouTube Music device without a join key has no rooms.
- **The hosted coordinator admits a device two ways.** With the join key: the operator runs `hocket-coordinator --data-dir D pair --url wss://…/ws`, which prints the join link as text and a QR code (the key itself lives in `<data-dir>/join-key`), and a device with it joins its own account's room; the coordinator proves the same key back. Or, for Navidrome only, with its login: started with `--navidrome-url`, the coordinator takes a device's Subsonic token and salt (never the password) in place of a MAC, checks them with one `GET {url}/rest/ping.view` against that one server and drops them. That device can't check the coordinator's proof and relies on TLS, so it sends the login only over `wss://` (or `ws://` to loopback), never to a `ws://` coordinator on the LAN. The server URLs are compared up to case, a default port and a trailing `/`; a device on another server is told which one the coordinator checks. Five wrong passwords (the server's error 40; no answer doesn't count, nor do checks still running) for one account from one client address within 10 minutes lock that address's logins of the account out (not its join key holders, nor its devices elsewhere) for 1 minute, doubling each time up to 15. The client address is the socket's peer and no forwarded header is trusted, so behind a reverse proxy every client is the proxy's address: there the per-address limits apply to everyone together. A device told its login is wrong (`Refuse{LoginRejected}`) stops sending it until the password changes or the user signs in again, and shows it like any wrong password (an `auth` Error naming the account). A socket has 15 s to be admitted, and one address may have 8 waiting in a room.


### Handoff

Not instant, deliberately. When the picker opens, targets pre-buffer while the current device keeps playing, so there's no dead air while you decide.

> Figure: Cap the pre-buffer fan-out; targets discard buffers on a timeout if nobody picks them.

- **Any device can pull playback to itself.** Picking "this device" asks the owner, through the room, to hand off as if it had picked it. If no handoff lands within 3 s (an older coordinator that drops the request, an owner that is gone), the device takes the lease over from the owner's last stamp.
- **Sleeping devices are hidden.** Presence means currently connected, which removes the push-notification problem entirely.
- **Scrobbling follows transport.** Same token, unambiguous, works offline through the outbox the playing device already has.
- **Accumulated `playedMs` travels with the track**, so taking over 90 seconds in doesn't silently eat the scrobble.
- **Dedupe is the coordinator's one optional job** — a short log of submitted `(trackId, startedAt)` pairs.
- **Unplayable items skip.** A device that can't play an item marks it unavailable and moves on, with a line in the player. The handoff doesn't fail, playback doesn't stop, and nothing scrobbles.
- **Headphone handoff (on by default, Connect & devices settings).** Headphones connecting to a device pull playback there when another device plays, or paused within 15 s (the same headphones leaving it usually pause it). It is the one exception to never resuming on connect: moving your headphones is a deliberate act. A toast says "Moved from X", with Undo only when X was playing: a handoff always lands playing, and a paused play moved back would start on a device whose headphones just left. Android counts Bluetooth, wired and USB outputs appearing, so a car or Bluetooth speaker counts too. Desktop counts an output that connected in the last 10 s and is now the system default, from Chromium's device list (ALSA doesn't show PipeWire's Bluetooth sinks), polled on Linux, where Chromium only hears udev. On Android it only works while the playback service runs (the app is open, playing, or was in the last 5 minutes); on desktop, while the app runs. Either way the device must be in the room.

### Cast

Android casts to Chromecasts through the Google Cast SDK, as a stopgap until a Rust CastV2 renderer in the core can do it on every platform. A Cast receiver is a **renderer of the phone, not a Connect peer**: it can't hold the lease or speak the wire protocol, so the phone keeps both, and the receiver is just where its audio comes out.

- **One seam.** `Command::SetRenderer` tells the core the backend now plays elsewhere. Sources then resolve to the server's stream URL, which the receiver fetches itself; downloads, the stream cache and `hocket-stream://` can't reach it. Formats the Default Media Receiver can't play are transcoded to mp3 (320 kbps), unless the network profile already transcodes them to something it plays. The current item reloads at its position.
- **Receivers that claim too much.** Some receivers accept a format and then crash on it (the Pixel Tablet's, on FLAC: its renderer process dies right after `play()`). Nothing is hard-coded: a session that ends with an error within 10 s of starting an untranscoded track sends `Command::RendererFailed`, the core notes that format for that receiver id (only hi-res files of it, until a plain one fails too), and the phone reconnects, once per track, which reloads the track transcoded at the position it stopped. Ends that mean the receiver app was stopped or replaced don't count, and mp3 (the transcode target) is never noted. Every other receiver stays lossless. The Rust renderer later sets the same state.
- **Current plus next.** The follow-up is always preloaded on a renderer, gapless setting or not, so the receiver's own queue carries on while the phone dozes. The phone holds a wake lock and a Wi-Fi lock while the receiver plays, to queue the item after and keep the lease alive. A phone gone for good stops the music after the queued track: the detach-and-keep-playing property is the one thing this gives up.
- **Coming back pauses.** A session ending from either end brings playback back to the phone, paused where it was, rather than bursting out of its speaker.
- **Others see it.** Stamps carry the renderer's name, so other devices show "Pixel → Living Room TV" and control it through Connect as usual.
- **Volume** is the receiver's: hardware keys, the notification and the Connect volume all drive it. Per-track gain has nowhere to go on the Default Media Receiver.
- **Offline, nothing casts.** The receiver can't reach a download, so offline every item skips.
- **Trade-offs.** Stream URLs carry the account's non-expiring Subsonic token and salt, and go to Google Play services and the receiver. A receiver that can't reach the server (a VPN-only or `.local` address, an untrusted certificate) ends the session with a message saying so. The SDK is proprietary, so a FOSS build (`-Phocket.foss=true`) leaves it out.


## Resume and recovery  
*Status: decided*

The coordinator keeps a replica of the session and the saved queues so a device that wasn't present can pick up. It stays a cache with an expiry: every device persists its own complete session, and if the replica and a live device disagree, the live device wins.

| Stored | Detail |
|---|---|
| Session | Context, cursor, history, shuffle permutation, insertion list, and `(position, takenAt, isPlaying)` as last received. |
| Saved queues | The LWW set, scoped per account. |
| Leases | Per-device last-seen and the current transport lease. |
| Plays | The shared listening history: the last 5,000 plays of 90 days, `(trackId, playedAt, playedMs, deviceId)` numbered in arrival order under a log id. Devices push every play the log has not acknowledged (offline plays included, when the room is next reachable) and read what they have not seen past a per-log mark; the play's `(trackId, playedAt)` identity keeps it to one row everywhere. Never sent in `Welcome`. |
| Not stored | Library metadata, anything re-derivable. |
| Write cadence | Track change, queue mutation, play/pause, plus heartbeat. Never on position ticks. |


### Split-brain, not storage, is the hard part

A device going quiet might have died or might have lost network and kept playing. Transport ownership is a lease with an expiry, renewed by heartbeat every 5 seconds and lapsing after 20 (slower, with the window scaled to match, while a device is alone or in battery saver), carrying a monotonic epoch that increments on every ownership change. A device reconnecting inside the window keeps ownership. Deliberate takeover from the picker always works immediately — the lease only covers failure.

> Figure: Without a fencing token both devices end up playing at once, and it only shows up on flaky wifi.


### Resuming is always explicit

- A returning diverged device doesn't merge and doesn't overwrite — its state becomes a saved queue entry.
- Never auto-resume on connect. Opening a laptop should not start playing music.
- The OS's playback resumption (Android's resume card, a headset's play key while the app is stopped) counts as explicit: it only happens when someone presses play.
- Surface it dormant in the player bar: *Pixel was playing Track · Resume here*.
- Don't extrapolate position across the offline gap. Past about an hour, snap to the start of the track.
- Without a coordinator this degrades rather than breaks: on LAN the elected coordinator holds the replica. A device that was never present and can't reach a peer gets nothing, and the UI says so.


## Offline and sync  
*Status: decided*


### The mirror

Local SQLite is the source of truth for the UI. Sync by paging `search3` with an empty query, which returns the whole library and is now flat at every offset rather than degrading with depth — it was optimised for exactly this. Incremental refresh on launch (unless the last one was under 15 minutes ago) and on a timer (`library.syncIntervalMinutes`), with a full reconcile every `library.fullReconcileDays` because Subsonic's delta signals miss deletions. A failed sync waits before the next try, doubling from a minute up to the refresh interval, and a new network retries it at once. API answers are fetched gzip/brotli-compressed; audio is fetched byte-exact.

The app is usable immediately while the mirror builds, browsing server-backed, with views switching over as tables complete and progress shown in the job queue. Blocking first run behind a sync is a first impression you don't get twice.


### Offline mode and data use

The core acts on an *effective* network: the one the platform reports, or none at all while **offline mode** (`network.offlineMode`) is on. Offline, effective or real, only downloaded and fully cached music plays, the rest is skipped and dimmed in lists, and nothing goes to the server or the coordinator (the LAN tier stays up). Every job that needs the server waits queued (`Job.waiting = offline`) and starts by itself when the network allows; a job that fails because the network went away mid-run goes back to the queue instead of the problems list.

Everything that costs data is decided by whether the connection is **metered**, never by its kind, so a phone hotspot counts like mobile data:

| Metered connection | Behaviour |
|---|---|
| Downloads | Wait for an unmetered connection with `downloads.wifiOnly` (default on), with their covers and lyrics (`Job.waiting = metered`). |
| Streaming | The `metered` transcoding profile (Opus 128 by default). |
| Prefetch | Off, and read-ahead limited, unless `storage.prefetchOnMobileData`. |
| Data saver (`network.dataSaver`, default on) | No early load of a next track that would stream (one on the device still plays gaplessly), no full reconciles, no server search, lyrics only for what plays, and a larger cached cover reused rather than fetching another size. |

A download keeps its covers and the server's lyrics, so playing it offline needs nothing else. Desktop reads the link's kind, network id and metered flag from the OS where it can without a native module (Linux via NetworkManager, macOS for an iPhone hotspot; Windows reports only online/offline), and re-reports it on wake and unlock even when unchanged.


### One outbox

Ratings, playlist edits, play counts and scrobbles are all durable pending mutations with retry and conflict handling. Built once, generically — it's also what makes undo free for anything still unsent. Scrobbling follows Last.fm's rules: 50% or 4 minutes, whichever first, 30-second minimum track length, "now playing" at start, seek-skipped time not counted, and every repeat-one pass scrobbling like any other play.


### Downloads

| Concern | Decision |
|---|---|
| Separation | Downloads are pinned and never auto-evicted; the stream cache is evictable. Different directories, different policies, so a night of streaming can't evict an album you took offline. |
| Pins | Songs, albums and playlists, managed from a downloads list in settings. |
| Playlist pins | Track dynamically — the playlist changing enqueues downloads and removals, visible in the job queue. Album and song pins are fixed sets. |
| Payload | Original file by default, optional per-profile transcode for space. Gain values computed and stored at download time, since transcodes routinely drop the tags. |
| Limits | No hard cap. Show total size and warn past a configurable threshold on mobile. Out of space fails loudly into the problems list rather than silently dropping a pin. |


## Audio path  
*Status: decided*

Desktop playback does not go through Web Audio. `decodeAudioData` holds the whole file as float32 PCM — roughly 21 MB per minute at CD quality, doubled for gapless preload — and the streaming alternative gives up sample-accurate transitions. So **Symphonia for decoding, cpal for output**, both in the core, with the DSP chain in between.

| Stage | Notes |
|---|---|
| ReplayGain | Track and album gain from OpenSubsonic fields, plus a user preamp. |
| Equalizer | Biquad bands in the core. Own preamp and clipping protection, since gain plus boosted bands will clip. |
| Normalisation | Same chain, so queue-wide levelling doesn't fight ReplayGain. |
| Output | Device selection per platform. Bit-perfect and sample-rate switching are reachable here in a way they never were through Chromium. |
| Gapless | On by default with a toggle. It's the natural behaviour of one continuous output stream; encoder padding is trimmed using LAME and iTunes headers, and FLAC has nothing to trim. |
| Formats | Transcoding profiles carry a "can't decode natively" list rather than only a bitrate preference, and vary per network *and per platform*. Symphonia covers ALAC but not Opus, WavPack, APE or DSD, so desktop fetches those transcoded; Android still has ExoPlayer's constraints. Both lists live in `audio/formats.rs`. |
| Errors | Inline in the player bar, auto-skip after a couple of consecutive failures, detail logged to the problems list. A failed track never scrobbles and doesn't count as played. |


## AutoMix  
*Status: decided*

Transitions between consecutive tracks, from a plain crossfade up to beat-matched blends in the manner of Apple Music's AutoMix. This reverses the earlier deferral of crossfade: it does invent audio that isn't in either file, so it is **opt-in**, with a three-way setting — **Off** (the default), **Crossfade** (a fixed-length equal-power fade, seconds set by the user) and **AutoMix** — synced across devices like the other playback settings. `docs/automix.md` is the implementation spec.

| Concern | Decision |
|---|---|
| Where it mixes | On the playing device, always. Connect moves control, not audio, and offline playback must keep working; a server-side mix (Music Assistant's model) would give up both. |
| When not to mix | The next track follows on the same album in track order; either track is tagged gapless (`iTunPGAP`) or the pair joins without a gap; Classical, Spoken word (audiobook, podcast), Live and Soundtrack/Score; repeat-one; the sleep timer's end-of-track mode; a Cast renderer or bit-perfect output. Gapless still applies to everything not mixed. |
| Handover | Each transition has one handover point, usually mid-blend. `Ended` and `TransitionedToNext` fire there, so scrobbling, now-playing, lyrics and Connect stamps switch at the moment the incoming track takes over. The incoming track's reported position is its real position, already a few seconds in. The progress bar keeps the real file length and hands over early. |
| Controls mid-blend | Next before the handover completes the transition at once; after it, it's an ordinary skip. Seek cancels the mix. Pause pauses both. A Connect handoff mid-blend starts the incoming track on the new device, unmixed. |
| Late queue edits | The transition is committed about 30 s before the mix-out point. An edit to what plays next after that still wins and gets a plain fade; it is never silently pushed to the track after. |
| Analysis | Beat This! (CPJKU, MIT code and weights) through `beat-this-rs` for beats and downbeats (its small checkpoint, embedded in the binary, run by the pure-Rust `rten`), plus a loudness envelope of each track's head and tail, plus where someone sings or raps in the first and last ~36 s (musicnn's MagnaTagATune model, ISC), plus the musical key of the whole track, its first and its last minute (chroma against key profiles, our own code). One versioned record per track. Never computed on phones. |
| Vocals | A singing-voice *detector*, not synced lyrics and not stem separation (Demucs-class is too slow for the worker on CPU). Blends keep one voice at a time: the usual length with the handover between A's last voice and B's first, else a blend short enough for the instrumental gap, else either with B entering at a later downbeat up to 20 s past its first (past chops or ad-libs, never into its main voice), else the blend moved up to 20 s earlier into an instrumental break in A, else a short blend with an early bass swap and a presence cut on A. Without voice data (old or loudness-only records) the planner is unchanged. |
| Where analysis comes from | An opt-in worker in the coordinator, with its own non-admin Navidrome account, analyses the whole library once at low priority. For YouTube Music, `--analysis-ytm` analyses on demand only the tracks members asked for and missed, anonymously unless given `--analysis-ytm-cookies`. Desktops analyse on a miss and upload. Phones only read; with no record they fall back to a loudness-based plain fade. |
| Where analysis lives | The coordinator stores records in SQLite per server, readable and writable by every admitted account that uses that server; YouTube Music records are keyed by video and format. Devices keep a local copy so offline playback still mixes. This is the coordinator's first state that isn't per room, and the worker its first contact with audio; with the worker off and no YouTube Music cookies it holds no credentials. |
| Keys | Harmonic mixing on the Camelot wheel: compatible keys (same, a fifth, relative major/minor) or unknown ones keep the usual blends; near keys stop short of the longest; clashing keys get a 4-bar blend or the shortest beat-aligned fade. Keys below a confidence threshold count as unknown. |
| Order | With AutoMix on and the order Hocket's (shuffle, autoplay/radio), the playing device moves the best-mixing of the next six entries up to follow the next track, only when clearly better, never more than three times past the same entry. User-queued or added entries and in-order albums and playlists are never moved. |
| Tempo | Only the outgoing track is time-stretched, and only when the tempo gap is within 8%, ramping over the bars before the overlap. Pitch-preserving stretch was deferred as "not wanted" for playback speed; it is wanted here, over seconds rather than whole tracks. |
| Android | Stays on ExoPlayer — audio focus, routing and offload-free power behaviour remain the platform's. A Rust DSP stage runs as a Media3 `AudioProcessor` (which also gives Android the in-app EQ and ReplayGain boost), and transitions mix a pre-rendered outgoing tail into the incoming track there. |


## OS media session  
*Status: decided*

The OS APIs don't need audio — the audio requirement belongs to Chromium's `navigator.mediaSession`, which only publishes once an audible player exists in the page. Since desktop audio comes out of Rust, Chromium never has a player, so the silent-loop approach would mean holding an output stream open permanently to describe a player that lives elsewhere.

Native instead: a napi-rs addon over **playwire**. Souvlaki was the obvious candidate but has been unmaintained for over a year, with no shuffle or repeat on any platform, capability flags hardcoded true, `mpris:trackid` as a literal `/`, no `DesktopEntry`, no `MPNowPlayingInfoPropertyPlaybackRate` — without which the macOS scrubber never advances — and a macOS backend reading seek position out of a private ivar. Several of those hit features we want directly.

| Detail | Why it matters |
|---|---|
| Maturity | playwire is newer and less proven than souvlaki was. Budget for contributing fixes upstream. |
| Position | Publish every tick. playwire diffs against the last snapshot, and MPRIS `Position` is deliberately not change-signalling — clients extrapolate from rate and the Seeked signal. |
| disable-features | Switch off `HardwareMediaKeyHandling` and `MediaSessionService` in Electron, or any renderer audio at all will make Chromium grab the media keys. |
| Artwork | Resolve through the image cache to a `file://` path. A remote URL may work in one place and silently fail in another. |
| SMTC + tray | Windows ties the session to an HWND. Destroying the window on close-to-tray kills it, so anchor to a persistent hidden window. |
| MPRIS extras | Shuffle, LoopStatus, Volume and Rate as properties; Linux widgets surface them. `DesktopEntry` fixes app identity. |

One `MediaSessionAdapter`: set metadata, set playback state, receive commands. Media3 implements it on Android, the playwire addon on desktop, and both are fed by whichever device currently owns transport.


## Library and bulk edits  
*Status: decided*


### The job queue

Subsonic has no batch endpoint for ratings, so rating 3,000 tracks is 3,000 calls. The queue is general: bulk rating, downloads, library sync, playlist import and outbox flushing are the same shape — durable, bounded concurrency, resumable after a crash, cancellable. One progress indicator at the top right of the content area, near search, with a popover listing individual jobs. Playlist adds are batchable through `updatePlaylist` and stay cheap.


### Lists

- Virtualised, never paginated.
- Selection keyed by ID, not row index.
- Select-all is a predicate over the current filter, not 50,000 materialised IDs.
- Shift-range, ctrl-click, full keyboard navigation on desktop.
- On Android, a list of four screens or more (a playlist's or album's page, the library's songs, playlists, genres, albums and artists) has a fast-scroll thumb at its end edge. It shows while the list scrolls and fades 1.5 s after it stops; while it shows, pressing it and dragging takes the list with the finger, end to end in one sweep (a grid a row at a time). Hidden, it takes no touches, so rows under it work as ever.
- Screen reader labels from the start — retrofitting them onto a virtualised multi-select list is miserable.


### Playlists

- Only the owner edits a playlist. The core refuses edits to anyone else's (the apps don't offer them), and a smart playlist's songs stay read-only.
- Folders live in the names (`Rock/90s/Grunge`, `\/` for a literal slash, with `library.playlistFolders` on). Moving playlists to a folder, renaming a folder and ungrouping one (its contents move up a level) are renames of every playlist of yours inside it, undone as one step. Someone else's playlist in the same folder stays put.
- Sort is a one-off reorder, not a live order: title, artist, album, year, duration, date added or shuffle, with ties in album order. Like every playlist edit it is rebased on the server's current order when sent, so songs added elsewhere meanwhile stay, after the sorted ones.
- Remove duplicates keeps each song's first copy. Duplicate copies the songs the server has when the change is sent, so it works on someone else's playlist or a smart one too, and the copy is yours, named "… copy" in the same folder.
- Custom covers go through Navidrome's native API (`POST`/`DELETE /api/playlist/{id}/image`, 0.61+; JPEG, PNG, GIF or WebP up to 10 MB). Online only, with no undo. The cover id changes with the image, so cached art refreshes.
- Editing a smart playlist's rules is tracked in #385.


### Search

Local-first, instant as you type. `search3` fires in parallel only when local results are thin, appending below a divider with the container height never shrinking between the two, so nothing shifts under the cursor.


### How failures surface

Nothing interrupts. The job indicator gains a "finished with problems" state and its popover lists what failed with a retry action; outbox failures accumulate there too. The only thing that gets a toast is an action the user just took failing immediately.


## Filters and autoplay  
*Status: decided*


### One builder, four outputs

The filter model is a superset of the NSP rule vocabulary, with each field tagged server-expressible or not, so the builder says live whether a filter can be pushed server-side rather than failing at save time.

| Output | When |
|---|---|
| Local filter | Always. Full vocabulary, live, including downloaded state, cache state, local play history and sonic attributes. |
| Smart playlist | When rules are expressible and the native API is reachable. Behind a capability flag until the official API lands. |
| Static playlist | Always. Runs the query and writes track IDs. |
| Export .nsp | Always. Drop it in the playlist folder; Navidrome imports it at scan time. |

Smart playlists built on user interactions update against the owner's interactions, so per-user personalisation needs separate files with separate ownership — ownership has to be explicit in the UI.


### Autoplay

An ordered chain, because providers fail and return empty. With the AudioMuse plugin installed, Navidrome answers the standard `getSimilarSongs2` and `getArtistInfo2` endpoints with sonic analysis instead of external metadata, so the default path needs no special handling and simply gets better when the plugin is present. The `sonicSimilarity` extension adds `getSonicSimilarTracks` with a per-match similarity score, which is worth using directly: it lets the UI explain why something was queued and lets autoplay hold a quality threshold.

Sources in order: sonic similarity, Navidrome's similar-songs and top-songs and random endpoints, any saved filter. Seed from a rolling window of recent tracks rather than only the last one so it drifts with the session, keep a recently-autoplayed exclusion set, and allow per-context overrides.

Sonic attributes — BPM, key, energy, mood — also appear as filter fields, sort options and track details. Nothing more ambitious than that.


## Lyrics  
*Status: decided*

Navidrome 0.63 parses synced sidecar lyrics in TTML, ELRC, SRT, YAML and LRC with word-by-word karaoke timing and multi-voice agent layers, exposed through the OpenSubsonic v2 lyrics extensions. So syllable timing arrives over the API as structured data.

| Decision | Detail |
|---|---|
| Parsing | Adapt the v2 structured shape to a renderable model in the core. No client-side format parsers — the server has already done that work. |
| Tiers | Syllable, line, unsynced, degrading honestly. Never interpolate syllables across a line's duration to fake the top tier. |
| Multi-voice | Agent layers are rendered — per-voice alignment for duets and call-and-response, as Apple Music does. Both platforms. |
| Timing | Driven by the same extrapolated position the Connect protocol computes, so lyrics stay correct when audio plays on another device. Per-track user offset stored locally. |
| Sources | Server first. External fetch is opt-in, off by default, since it reveals what you're listening to. Everything fetched is cached. |


### Desktop rendering

**AMLL** (`@applemusic-like-lyrics`) for the lyric display — it targets the iPad Apple Music look, and its word gradient transitions are built on the Web Animation API. Its lyric player is DOM-based, so it brings no WebGL renderer with it.

**Kawarp** for the fluid background, not AMLL's own background component. AMLL's background needs PIXI as a peer dependency; Kawarp is zero-dependency WebGL and runs its Kawase blur on small textures only when the image changes, leaving per-frame work as just the warp shader. Feed it from the artwork cache via `loadBlob`, and tune tint and saturation to match AMLL's lyric styling.


### Android rendering

Native Compose, syllable-synced from the start, matching Apple Music as closely as possible: active line focus, depth-of-field blur on inactive lines, continuous syllable gradient sweeps, sub-voice styling. No WebView. `mldl-android` and Spicy Player are both native Compose implementations worth reading as reference, licences permitting. AGSL on Android 13+ is the Kawarp equivalent for the background.


### Performance budget

AMLL's own guidance: mainstream CPUs from the last five years manage 30fps, 60fps wants 3.0GHz or higher, 144fps wants 4.2GHz. That's the lyric component alone, before a fullscreen WebGL background. The fullscreen player is the one screen someone might leave open for an hour.

- **Hidden, minimised or fully occluded** → stop both renderers. `requestAnimationFrame` throttles here anyway, but stop explicitly so nothing wakes the GPU.
- **Visible but unfocused** → keep animating at a reduced rate, around 24fps for the background. Pausing on blur alone freezes the second monitor, which is wrong.
- **Focused** → full rate.
- The animated background has its own always-off setting, independent of battery saver.


### Battery saver

A level, not a toggle: Off, Light, Medium or Max, each turning off more, and on mobile a Custom set built from the same switches. "Engage automatically" (the system's power saver, or a laptop on battery) is on by default and raises the level to a chosen one (Medium unless changed), never lowering one picked by hand.

- **Light:** animated backgrounds hold still (a cached blurred still), the seek bar's wave stops moving (Android; the desktop's seek bar is straight), lyrics run at 30fps without their depth blur.
- **Medium:** also caps the player and lyrics at 60 Hz, and Connect keeps in touch less often even with other devices around.
- **Max:** also simple lyrics (a whole line lights at once), no immersive artwork, no blurred artwork, smaller artwork.

The levels only cost looks. What saves the most battery is on for everyone: progress bars update four times a second, Connect pings rarely while a device is alone, a playing track is fetched to its end in one burst so the radio can sleep, and the Wi-Fi lock is dropped while the audio is on the device. Battery saver does not pause prefetch: fetching ahead in one go is what lets the radio rest.


## Player features  
*Status: decided*

| Feature | Decision |
|---|---|
| Ratings | Tracks and albums, not artists. Stars and loves fully independent; an optional one-way bridge sets loved above a configurable star threshold, off by default. Subsonic ratings are integers 0–5, so no half stars. |
| Caching | Images, lyrics and metadata, each with its own policy, separate from downloads. Artwork requested at a small set of fixed sizes and cached per size — never downscale a large one for a grid. |
| Sleep timer | Including stop-at-end-of-track. |
| Listening stats | Built from local play history, so it works without server support. That history includes the plays of the account's other devices, shared through the room's play log; a play learnt that way counts toward stats but is never scrobbled by the device that learnt it. |
| Settings | Every key carries a scope flag — device-local or account-synced. Synced keys ride through the coordinator, merged LWW. A master sync toggle, on by default. |
| Config backup | A versioned document with migrations. Secrets handled separately. |
| Customisation | Choose-and-order over a curated action set: context menu items, sidebar items, media session buttons, keyboard rebinding, and the swipe actions of song rows (left and right, the queue and the stash apart from other lists). Accent colour and dynamic colour from artwork. Not arbitrary layout, not a theming engine. |


### The action registry

Every user-visible action is a first-class object: id, label, icon, applicability predicate, handler, inverse. Menus, context menus, keyboard shortcuts, the command palette, media session buttons, remote actions and undo labels are all generated from it. Without this, each customisation setting is its own plumbing and undo has to be built per feature.

### Item menus

The song, album, artist, playlist and saved-queue menus are one layout on every platform, built by the core (`Query::Menu`, `crates/hocket-core/src/actions/menu.rs`). Each row has a section, which fixes its place: the play strip, rating and Love, organise (Add to playlist, Stash, Pin to Library, Add to library, saved-queue actions), go to (album, artist), keep (Download, Share), about (info, Open in Genius, Lyrics timing), then removing and deleting. Pairs (Love, Download, Pin, Library) and the six ratings are one row each. Share, info, Genius and Lyrics timing are the app's own, offered when the app says it can; Sleep timer, Start over and Select songs are screen extras the app puts first; the phone keeps the Sleep timer under More until it is set.

- **Song first by default.** The heart is in view and the stars are not (`rating` defaults to Hidden, and so does the player's rating, `display.playerRating`). A song's short list is Add to playlist, Go to album and Go to artist; Stash, Pin to Library, Add to library, Download, Share and the info wait under More; Open in Genius and Lyrics timing are hidden until the user adds them. Saved-queue rows and removing stay in view.
- **Preview is the artwork.** Not a row: tapping a song menu's cover plays a 30-second clip of the song (`PreviewStart` with `clip`, from 30% in), this device only, what was playing paused and given back when it ends or the menu closes. While it plays a ring over the cover fills with the clip and holds a pause button (play while paused); a tap toggles it. The player's own menu doesn't preview the song that is playing.
- **Where it was opened** changes it: an album or artist page drops the row that goes to itself, and only a playlist you can edit offers removing a song from it.
- **The phone folds.** At most six rows sit in the short list (screen extras count), the rest under More, chosen by each row's default tier and priority; Go to album and Go to artist have the highest priority, so they're the last to fold. A menu of seven rows or fewer folds nothing of its own, but a row the user put under More stays there. Removing and deleting are always last and always in view, after a gap.
- **Desktop doesn't fold**: every row, a separator between sections.
- **Customisation** is per row, not an order: Shown, Under More (the phone's) or Hidden, synced as `menu.overrides`, which stores only changes from the default. The play strip and screen extras aren't customisable; Rating, Love and removing are shown or hidden.


## Interface  
*Status: decided*


### Desktop layout

Panes, the desktop's own look (Android stays Material 3 Expressive), calm like Spotify's or Apple Music's so the content has the room: the window is a near-black neutral ground (`#0B0B0D`), and the sidebar, the content and the side panel are rounded panes (12px) a step lighter (`#151517`, wells and cards inside them `#1F1F22`) floating on it with an 8px gutter; the light theme is the same neutral greys inverted (ground `#EDEDEF`, white panes, wells `#E6E6E9`). No tint in the surfaces: the accent (chosen, or taken from the artwork) is for selection, what's playing and the primary buttons only; secondary buttons, chips, counts, hovers and the sidebar's current place are neutral. Modest corners elsewhere (8px cards and tiles), full pills only for chips, the search field and round buttons; nothing changes shape when pressed and motion is quiet (short fades and decelerating moves, no overshoot); covers fade in (150 ms) over a placeholder once loaded rather than popping in. The arrow cursor everywhere but real links, and no text selection on chrome (buttons, rows, headers, the sidebar): only text fields and real text (a playlist's description, an artist's biography, a file path) select, with the I-beam. Unbounded for the word mark and the brand page titles, Geist (bundled and preloaded with the page, docs/brand.md) for everything else, 40px icon buttons (44px in the fullscreen player).

- **One title bar**, the app's own top bar: macOS keeps its inset traffic lights; Windows draws its caption buttons over the top bar's right end (`titleBarOverlay`, in the theme's colours); Linux has no frame and the app's own minimise, maximise and close. The window opens in the last theme the app used (no dark flash for a light theme).
- **Trackpad swipes**, the desktop's version of the phone's swipe actions: two fingers sideways on a song row run its swipe actions (the same synced settings as the phone's), on a queue row or a stashed song remove it by default, on the now-playing artwork skip, and over the page go back or forward. Haptic ticks on a Mac's trackpad lead up to the point where letting go runs it, and a firmer click marks it. Never the only way: the menus, buttons and keys do the same. A mouse wheel never swipes. Settings → Gestures turns them off and sets sensitivity and direction (desktop/README.md "Panel and keyboard conventions").
- **Top bar**, on the ground: the sidebar toggle (Ctrl/Cmd+B), back and forward, the search field (a pill, left-aligned after them), then the stash chip, jobs and problems, and the window controls where the app draws them.
- **Sidebar**, one scrolling pane: the places, plain icon and text rows — Home, Recently added, Songs, Albums, Artists, Genres, Playlists, then any extra place Settings → Customisation adds (Filters, Downloads, Stats, Recent queues; the rest are always there). There is no Library page on the desktop (the phone keeps its hub): the sidebar lists the places itself, and the phone's Library place (a shortcut, the palette) opens Recently added. Then **Your library**, one list: the pins first (in pin order, a small pin before each one's second line, doing what their pin says when clicked), then every playlist and the albums and artists played lately (as a queue's context or through their songs). Its header sticks while the list scrolls: the title, a filter field, the sort (Recents, the default; Recently added; Alphabetical) and Create (New playlist, and New folder with playlist folders on), then Playlists / Albums / Artists chips, which narrow the pins too. A row is the cover (round for an artist), the title and the kind with the owner or artist; the playing one is marked; click opens, right-click is the item's menu, and it drags onto the queue. With playlist folders on, the playlists sit in a **folder tree**: a folder row (its icon, name and count) takes the place of its most recently active playlist (by name, folders come first); its chevron opens it in place and its name opens the folder's page; which folders are open is remembered on the device. A pinned playlist stays with the pins, its folders as its second line. Typing in the filter flattens the tree, each playlist naming its folders. A playlist dropped on a folder moves into it (a rename on the server), and a drag resting on a closed folder opens it after 0.6 s. It is an ARIA tree: one Tab stop, arrows move, Right opens a folder or steps into it, Left closes it or steps out to it, Enter opens the row's page. New folder asks for the folder's name and its first playlist's (a folder is only there while it holds a playlist). The chips, the sort and the open folders are remembered on the device. Settings sits at the foot. Resizable by its right edge; **collapsed** (the toggle) it is a rail of the places' icons and the covers (a folder its icon, opening its page), the names as tooltips, as it always is below 900px.
- **Recently added**: the albums newest to the server and the playlists changed most recently, newest first in one grid, with All / Albums / Playlists chips (remembered on the device).
- **Playlists**: the pinned ones first, then the rest in the chosen sort, no Pinned or Recent sections. With folders on, a folder's subfolders come first, and inside a folder a trail leads back up (`Playlists › Rock › 90s`), each folder above a link; New folder sits beside New playlist.
- **Albums, Artists**: the pinned ones first in the grid (a pin badge on each; a pinned item shows only there, not again in its place in the sort), then the rest in the chosen sort, no Pinned or Recent sections. A selection over the pins names them by id and the rest by their rows in the list's query.
- **Songs**: a compact header (the title, the count) over the **list toolbar**: Play (filled, the page's one accent element), Shuffle, Filter, a chip per active filter (its ✕ removes it) and Clear all, then a find-in-list box (title, artist or album) and the sort button ("Recently added ↓") at the end. Play and Shuffle act on the whole list as filtered and sorted, rows not loaded included; with rows selected they read "Play 12" / "Shuffle 12" and act on those. Filter opens a small popover (Loved, Downloaded, Genre, a year range, a minimum rating) whose choices apply at once; they are the core's track filter (`FilterNode`), so paging, select all and ranges cover the filtered list. The filters are remembered per view on the device; the find text isn't. Once the toolbar has scrolled away, a bar (the title, Play, Shuffle) fades in, stuck at the top, and the column labels stick under it. No Pinned or Recent sections.
- **Track tables** (Songs, an album's, a playlist's; Search and Downloads too) are spreadsheet-style and configurable per view, on the device: right-click a header (or Shift+F10 / the menu key on a focused one) for the column menu (each column as a check, the title always shown; move this column left or right; reset its width; reset columns); drag a header's edge to resize its column (a double-click on the edge gives its width back); drag a header to move its column (a line shows where it lands; the drag never sorts). A window too narrow for the user's columns still drops the least important first (the title never), without changing what is saved. Clicking a header sorts in every table: Songs and Downloads' available-offline list through the core (on Songs the header and the sort button are one sort); an album's, a playlist's or the search results' is a view sort done in the renderer over the whole list, remembered per kind (albums, playlists, search) on the device, where "#" (for search, the found order) puts the list's own order back. Sorted, a row plays the list in the order shown, "#" still shows each song's place in the list, and Delete / Remove from playlist act on those places; a playlist's rows drag to reorder it only in its own order.
- **Quiet rows**: a song's unset heart and rating show only on the row's hover, selection or keyboard focus (they fade in place, so the columns never move); a loved song's heart and a rated song's stars always show.
- **Detail pages** (album, artist, playlist): a cover with the pixels to fill the header runs edge to edge and fades into the page (the immersive header); a smaller one sits at its size on a wash of its own colour (darkened until white text holds at 4.5:1) that carries on behind the actions and fades into the pane.

- The sidebar on the left, the content, the now playing side panel on the right, and the player bar along the bottom on the ground (no divider).
- **Player bar.** Left: the artwork, title and artist, the rating (Settings → Appearance can hide it in the player), add to playlist and More (the song's menu, which carries love). Centre: shuffle, previous, a round play/pause in the ink colour, next, repeat (shuffle and repeat show a dot when on), and the seek bar — a straight track whose thumb shows while hovered, held or focused — with the elapsed time and the duration either side. Right: the sleep and battery badges, volume, then toggles for the side panel, lyrics and queue, the Connect pill (the device icon; the other device's name on the accent only while another device plays), the mini player and the fullscreen player. Below 900px it takes two rows.
- **Side panel.** One scrolling pane, resizable by its left edge (a drawer below 900px). It only shows once something is playing (asked for on the queue or the recent queues it shows anyway, to start something there); closing it is remembered on the device, across restarts, until it is opened again. The overview: the artwork (crossfading on track change; a cover whose bottom edge the classifier carries on runs edge to edge at the top of the pane, see Immersive artwork), title and artist with add to playlist and More, then tonal cards: Lyrics (the previous, current and next lines, following playback; hidden when the song has none), Up next (the next three songs) and About (album, genre, plays, format). Each card's link drills in, with a back arrow: Lyrics (the synced lyrics; a tune button in its header opens Lyrics options), Queue, About this song (the details, the file with Show in folder, similar tracks; the same view as the fullscreen player's) and, from the queue, Recent queues. Drill-ins slide along the x axis. The bar's lyrics and queue buttons (and L, Q) open the panel straight on that view, and close it when it is already showing it; the side panel button opens the overview. Open, view and width are remembered on the device. The old queue/lyrics split is gone: one view at a time has the whole height.
- **The artist** under the title (the bar, the side panel's overview, the fullscreen card) is the track's artist string as given ("Marlowe Reed feat. Juno"), one line, no album. Clicking it opens a small menu anchored to it: each artist on the track (to that artist's page, leaving the fullscreen player), a divider, then the album (cover, name, album artist; to the album's page). The title still opens the album.
- **Queue view** (side panel and fullscreen): a header with the queue selector (the queue's name and a chevron, dropping down the recent and pinned saved queues to restore, each with its menu for pin, save as playlist and delete, and a link to them all) and the Autoplay toggle; then the timeline (history above, now playing, playing next, the rest of the context, drag to reorder) and, with autoplay on, a note that it carries on with similar songs.
- **Fullscreen player** (F): the blurred, moving Kawarp background; the collapse button top right with the window fullscreen toggle beside it (no "Playing from" header: the queue's name is the queue view's selector); a controls card (title, artist, love, add to playlist and More, the rating, the seek bar, the transport with a round play button) as glass; and a pill bottom right with the Connect device (named only when another device plays), the Lyrics, Queue and About toggles (the one that is on goes back to the artwork alone), the sleep timer and volume (a popover). It opens on the view it was left on, the queue the first time; Q, L and Escape work as elsewhere. Three layouts:
  - *Columns* (card covers, windows wider than tall): the rounded artwork with the card under it, centred; a view moves the column to the left and takes the right. In every wide layout a view is one width, clamp(400px, 36vw, 640px), so its lines are as long whatever the cover; only where it sits differs.
  - *Immersive* (3:2 or wider, with a cover the classifier carries on): the artwork runs full height, flush to the top and bottom; the card floats over its bottom like Cider's. When both its left and right edges carry on, the artwork is centred with a continuation either side; when only the right does, it sits on the left, carried on to the right (a cover whose right edge is a card is a card). Opening a view slides a centred artwork to the left (a spring; with reduced motion it fades in there), its card with it, the left continuation going off the edge with it while the right one dissolves as below; closing the view slides it back. With the artwork alone, during playback, the card, the pill and the header fade out once the mouse has rested three seconds, and come back on any movement or key; never while paused, while the keyboard is in them, or with a menu open, and a local setting turns it off. A view shortens the carried-on part, which dissolves into the moving blur over a wide, soft edge, with a scrim coming in beside the artwork, so the view's white text holds 4.5:1 even over a light continuation; the view sits on that; the card does not move and keeps its glass. A crisp flat extension (a cover that ends in one colour, like a plain frame) whose colour holds text in its tone at 4.5:1 with no scrim, muted text included, is the exception: its colour runs on to the window's edge with the view open too, the artwork's own last 30% fading onto that same colour (where the art sits in a frame of that colour, a border round a photo, only the frame fades: the art keeps the hard edge it has on its other sides), and the view sits on it in the extension's tone (dark text, light glass over a light colour, as with the artwork alone; dimmed lyric lines no fainter than 4.5:1 allows there), so the whole player keeps one tone as views open and close. A flat colour that would need a scrim (a mid-tone, or a centred cover whose two sides disagree on the tone) dissolves like any other.
  - *Stacked* (narrow or tall windows): the phone's layout, the artwork (or the view, with a thumbnail by the title) over the card; a tall window's immersive cover runs full width on top, carried on below.
- **Lyrics options** (the sync type and source, the per-track offset, the lyrics size) are a small popover from a tune button, never a row over the lyrics: in the side panel's lyrics view header (it drops below), and from a right-click (or the context-menu key, Shift+F10) on the lyrics toggles in the player bar and the fullscreen pill (it rises above them; a click still toggles the lyrics). Nothing is added to the pill for it, so its buttons never move between views.
- Another device's dormant resume offer (the core's ResumeOffer) is not shown in the player; the core still tracks it.
- Job status and the problems indicator top right, near search — library activity, not playback.
- Always-on-top mini player: artwork thumbnail, title and artist, transport, progress. No queue, no lyrics.


### Immersive artwork

Apple Music's full-bleed artwork, without its animated covers (which we don't have): the full player's artwork runs edge to edge and is carried on past its edge, or stays a card when that would look wrong. One setting, `display.immersiveArtwork`: Automatic, Always (never a card for a square cover), Never.

| Style | What it draws | When |
|---|---|---|
| Mirror | The artwork flipped past its edge, blurring more with distance, fading into the moving background. | Nothing near the edge looks wrong flipped: no close-up face, no text, logo or sticker in the zone a reflection shows, not so busy the controls drown. |
| Extend | The colours along the edge carried on, softening sideways with distance. An edge already in one colour carries it on with a crisp edge, no fade: a white cover stays white all the way down, with dark controls. | The edge is plain: its very last row is one colour and the rows just above it are too (a band, a backdrop; a thin border under busy art is not), or most of the strip is (text on a plain background); or each column holds its colour (a horizon, a gradient). Crisp only when the row or 95% of the strip is one colour and the cover is smooth there (a fine grain, measured on the ~256 px cover the apps send rather than the 128 px resample, rules it out); a plain but textured edge (dark ground, grain, a ceiling tile) fades in like any other. A cover that ends in a solid strip (its outermost row on the ~256 px cover one colour, no grainier than a crisp edge may be, close to the few rows inside it, and backed by that colour in the strip above) carries it on crisp whatever the texture further in: a plain margin under a patterned band, a caption on it. |
| Card | The artwork as a rounded card on its own blurred, moving colours. | Everything else: close-up portraits, busy covers, text across the bottom, non-square art. |

- **The decision is the core's** (`hocket_core::artwork`), a pure function of the cover's pixels and the faces the platform found: both platforms decide the same, and it is tested once. Everything is measured on the cover resampled to 128 px in OKLab. Text and logos are small shapes standing out from the median of their surroundings (a median keeps edges, so the boundary of a large shape never counts) on a plain background (foliage and crowds are texture, not text), at two scales so bold titles count too.
- **Faces**: platform-side, only close-ups (at least a tenth of the width; a figure seen whole reflects like one standing by water). One rules a mirror out when it reaches into the zone a reflection shows sharply (the outer 12%, as for text): a portrait whose face ends clear of the edge mirrors its neck and shoulders, the face itself blurred past reading. Any face, wherever it is, rules out extending column by column (it would smear skin and clothes down the screen). Android's box, worked out from the eyes, ends between the mouth and the chin: a chin tip alone at the seam doesn't read as a face upside down, the mouth and nose do. YuNet's box takes in the chin, so it rules out a little more. Android uses the framework's `FaceDetector`, no dependency; the desktop has none yet. On a 504-cover library a frontal-only detector found faces on 72 covers where YuNet found 170: a better detector is the main thing left.
- **Four edges at once**: the bottom for portrait screens and narrow windows (and the desktop side panel's overview), the top for the room above the artwork on a phone (under the status bar and the player's handle; the art at the bottom of that strip, carried on upwards), the right and the left for wide windows (the artwork at the window's full height; the desktop floats its controls over the artwork's bottom). The left edge is decided like the right on the cover mirrored left to right, so a cover plain on one side only carries on that side. Wide, the desktop centres the artwork when both sides carry on, keeps it on the left when only the right does, and shows a card otherwise; a view always puts it on the left. Between the shapes, a card. Android reads `bottom` and `top`; the desktop reads `bottom`, `right` and `left`, plus `topLight` (the strip under its header). (`left` and `top` are newer: a layout from before them decodes to a card there, and a reader that doesn't know them ignores the keys.)
- **The side panel's overview** (desktop): with a bottom edge that carries on, the artwork runs edge to edge at the top of the pane (the pane's own corners clip it, no inset or shadow) and an extension fills the whole overview in its colour (its columns carrying on where it has them), down to the end of the scroll and never fading back, and every card is glass in the edge's tone over it (light with dark text over a light extension, dark with light text over a dark one), title, links and accents included. A reflection runs on behind the title and fades, behind the first card under it (Lyrics, or Up next without lyrics; from the title's bottom to that card's bottom, along a long smoothstep; that card near-opaque in the end colour so its text reads the same throughout), into its end colour: the cover's bottom strip averaged, toned (keeping its hue) so the text over it reaches 4.5:1; that colour then fills the rest of the overview like an extension's. Near the artwork, where its own detail still shows through a reflection or an extension's bridge, the canvas adds whatever scrim the text there needs, measured on what was drawn. The panel's scrollbars are hidden (wheel, trackpad and keys still scroll). It scrolls with the overview, switches with the scene on track change and redraws when the panel's width changes. The drill-ins are unchanged; a card cover keeps the rounded card.
- **Detail pages** (Android): an album's page shows its cover as the full player would (the same classifier, asked with the same setting, so a cover the player keeps as a card is a card here too): a mirror or an extension from the very top of the screen, under the status bar and the bar's icons with a shade over its top, the title centred under it. A mirror and a crisp extension meet the page as in the player; any other extension doesn't fade at all, its last rows stretched down from the edge into its colours, so the join is seamless. The whole page then carries on in the edge's colour under its scrim (light with dark text over a light one), every card, button and accent in a scheme built around it, and the bottom bar and its scrim follow it too, crossfading with the pages as they push and pop (a predictive back gesture included). A playlist (often a mosaic of its albums), a card cover, an artist's photo (a circle), a genre (its first album only stands in) or Never show a centred tile over the title instead, the page tinted from the cover's seed. Under the title: the artist, then the genre and year; then Play, Shuffle and the page's menu; then the album's notes (three lines, More for the rest). No heading over the songs; how many and how long go at the foot. An album's rating is in its menu, as a song's is. Covers are upscaled when the server has nothing bigger.
- **Album preview** (Android): pulling an album's page down from its top brings the cover out of the header after the finger, onto the full player's blurred cover. Let go past the threshold (a haptic detent marks it) and it docks in the middle as the first of a row of cards, one per song (the playing song's when it is this album's), each badged with where it sits (3 / 10). The card in the middle plays its song preview, as the menu's artwork does (30% in, but to the song's end rather than a 30-second clip, this device only, what was playing here paused and given back when the preview closes), and a swipe moves it on, a tick per song; near a song's end the row moves on by itself. Under the card, to its edges and as in the player: title, artist (with stash and love for that song at their end, each a toggle: stash adds it or takes it back out), the seek bar, previous / play-pause / next, then Play from here (the album from that song), a pill of its own. While it's up the bar and the mini player step away, as for a selection. Back, a tap beside the card, the close button, dragging the card back up, or swiping it down (it follows the finger down, then flies home) puts it away. Swiped on down towards the bottom of the screen, the card shrinks and a Play from here target rises there; let go over it (a detent marks it) and it's Play from here; flick it back up to think again. Playing from here, the bar and the mini player come back and the card drops into the mini player's thumbnail. The song carries on from the preview with no gap: the core loads it paused where the preview is, then on Ready moves it to where the preview has got to and starts it, stopping the preview once the main player is heard (another song starts at its top as usual).
- **The seam never cuts over**: the artwork's last stretch (18% on Android, 30% on the desktop, with a vignette there so the fade curves in towards the corners) fades onto a blurred copy of itself, and the continuation starts from that same blur, as one image. Except a crisp extension, where the artwork already ends in the colour carried on: only its last 4% fades, onto that colour, so a cover a level or a grain off it shows no line; and the colour carries the cover's grain (the core's measure, at least a faint dither), top and bottom, so a texture the classifier missed in the thumbnail doesn't stop dead at the seam. At the top (the strip under a phone's status bar) a crisp edge carries on the cover's first rows rather than one colour (`topRow`, from the core): smoothed sideways so a texture (fog, grain, noise, stars) never stretches into streaks, keeping only lines that stand out and run on into the cover (a rope off the top, a thin border); and the artwork's top fades onto it over more the grainier it is (4% on a clean edge, up to 12%), so a texture dissolves rather than stopping on a line. `scripts/artwork-eval.py` can only approximate what a phone sees: Android classifies the 320 px grid cover scaled to 256, which can land a borderline edge on the other side of the grain limit.
- **Contrast**: the controls follow the app's theme, unless what sits behind them (the continuation, not the whole cover) is almost all dark or light (80%), when they follow it. Centred, one tone serves both sides: theirs where they agree, the theme's where they do not, with the scrim that tone needs over the side that disagreed. The core sizes the scrim over the continuation for 4.5:1, and from the controls down the player fades partway (60%) to black under light controls, white under dark ones.
- **Rendering is a still**: drawn once per cover and window size (the desktop's canvas, Compose layers on Android); only the background beneath moves. Mirror's progressive blur needs Android 12; before it the reflection only fades.
- **Changing track, collapsing**: the desktop switches the artwork, its layout and the continuation together once the new cover is decoded and classified (the next track's ahead of time), crossfading the whole scene, so a new cover never sits beside the last one's continuation. On Android the artwork flying back to the mini player carries its fade out as it goes, its corners rounding to the thumbnail's.
- **Tuning**: `scripts/artwork-eval.py` runs the classifier over a folder of covers and draws what each would look like, grouped by style.


### Keyboard

| Key | Action |
|---|---|
| Ctrl/Cmd+K | Command palette — library results (songs, albums, artists and playlists ranked together by how well their own names match) then actions, indexed from the action registry |
| Ctrl/Cmd+F | Search within the current list or playlist |
| Space | Play / pause |
| ← → | Seek |
| Shift+← → | Previous / next track |
| Ctrl/Cmd+B | Collapse or expand the sidebar |
| Q · L · F · M | Queue · lyrics (the side panel's views, or the fullscreen player's) · fullscreen player · mini player |
| 0–5 | Rate the selection |
| Ctrl+Z · Ctrl+Shift+Z | Undo · redo |
| Ctrl+A · Delete | Select all · remove from playlist or queue |

All rebindable. Media keys arrive through the native media session, not here.


### Empty states

Setup is the entire first screen, nothing else: *Where's your music?*, then that source's sign-in. Every other empty state names the one action that fills it — an empty downloads list says how to pin something, an empty queue says nothing is playing. No illustrations, no tips carousel.


### Android v1

Media notification only. Lockscreen comes free with MediaSession. Now-playing screen with queue and lyrics reachable by swipe or tab rather than a side panel — the split panel and fullscreen player are desktop shapes. Widget, quick settings tile, Auto and Wear come later; they're shallow but they multiply the surface area of every playback state bug not yet found. *(Since: Auto, Wear and media browsers through the library session; system playback resumption; a now-playing widget naming the Connect device that plays; launcher shortcuts; Assistant's play-from-search; the audio-effect session broadcast for equalizer apps.)*

### Android on large screens

Phones (under 600 dp wide) keep the stacked, centred bar and mini player. Wider, the floating pill sits at the bottom start and the mini player at the end, on one row (as long as a mini player of 320 dp fits beside the widest pill); with the floating bar off, a standing rail takes the start edge (its menu shows the labels) and the mini player still sits at the end. Landscape pages lay the full player out in two columns, artwork beside the controls, so a phone on its side never scrolls; an upright tablet keeps the one column, its controls in a centred column. Landscape windows of 960 dp and wider open the player as a side panel grown out of the mini player rather than over the page — the desktop's split panel, the one exception to the line above: the page stays usable beside it, its Lyrics and Queue take over the main screen (lyrics in a readable column, the queue at full size), and its own button goes full screen and back. A panel left open is remembered across restarts; a rotation to portrait folds it back to the mini player rather than turning it into the full-screen player. The panel's tall shape takes an immersive artwork even on a landscape screen.


## Licence  
*Status: decided*

**AGPL-3.0 across the whole project.** The forcing factor is AMLL, which is AGPL-3.0 rather than permissive. GPLv3 §13 permits combining with AGPL code, but the combination carries AGPL's terms, so the desktop app can't be GPLv3 while using it.

For most desktop software AGPL's network clause would sit dormant. Not here: the coordinator is a server other people's devices talk to over a network, which is exactly the situation §13 addresses. The obligation is satisfied by keeping the source publicly available, which was always the plan, so the practical cost is nil — but it's a decision rather than an accident.

It's also arguably the more fitting licence for something whose whole shape is self-hosted infrastructure. The cost is that some contributors and downstream users avoid AGPL on principle.

| Dependency | Licence | Effect |
|---|---|---|
| AMLL | AGPL-3.0 | Sets the licence for everything it combines with. Renderer only — no AMLL code reaches the core or coordinator. |
| Kawarp | GPLv3 (org-stated) | Compatible. Confirm the repo's own LICENSE. |
| playwire | MIT OR Apache-2.0 | Permissive, no constraints. |
| Symphonia | MPL-2.0 | GPL-compatible through MPL's secondary-licence clause. |
| cpal, UniFFI, napi-rs | Unconfirmed, expected permissive | Check before shipping. |
| Beat This! / `beat-this-rs` | MIT (code and model weights) | Keep both copyright notices. CPJKU note that some training data is copyrighted or under limited CC licences; that doesn't change the weights' licence. |

> The alternative, recorded for the avoidance of doubt Staying GPLv3 would mean dropping AMLL and writing the desktop lyric renderer directly — less absurd than it sounds given a native Compose renderer is being built for Android anyway, but it throws away the single biggest shortcut in the plan. A third reading holds that the Rust core and coordinator, containing no AMLL code, stay separable under GPLv3; that's a judgement about what counts as one work and shouldn't be relied on without advice.


## Not doing yet  
*Status: deferred*

| Item | Reason |
|---|---|
| Cast beyond the SDK | A Rust CastV2 renderer for every platform, without the proprietary SDK (see Cast); then DLNA or AirPlay behind the same renderer seam. Expiring share URLs in place of the account token. |
| findSonicPath | Sonic paths from one track to another are a genuinely novel queue-building idea, but not now. |
| Playback speed | Pitch-preserving resampling of whole tracks is a real chunk of DSP work for a feature not wanted. AutoMix stretches only short outgoing tails (see AutoMix). |
| Tag editing | Out of scope — Subsonic can't write tags and Navidrome is scanner-driven. Playlists are the management surface. |
| Direct Last.fm / ListenBrainz | Navidrome already fronts these. |
| Automatic downloads | Listening-based auto-download is surprising and eats storage. Filter-driven offline sync covers the same want explicitly. |


## Still open  
*Status: open*

| Question | What turns on it |
|---|---|
| Name availability | Confirm before committing: `github.com/hocket`, `npm view hocket`, `hocket.app` and `hocket.dev`, and IP Australia classes 9 and 42. The only known collision is `ryolang/hocket`, a one-commit protocol spec under another org — not a conflict in any sense that binds. Fallback: Ripieno. |
| Distribution | Which channels — Play Store, F-Droid, GitHub releases, Flathub. The Google Cast SDK is the one proprietary dependency: the Play build includes it, a FOSS build (`-Phocket.foss=true`) leaves it out, until the Rust CastV2 renderer replaces it. |
| Auto-update | Blocked on distribution. Different per channel, and some channels handle it for you. |
| Code signing | Blocked on distribution. macOS notarisation applies to the native addons as much as the app. |
| Remaining licences | Kawarp's own LICENSE file (the org states GPLv3, but an org README isn't authoritative per repo), cpal, UniFFI and napi-rs. All expected to be fine; none load-bearing enough to block. |
| Android references | `mldl-android` and Spicy Player each need a licence check before any code is copied. Reading them for approach is unrestricted; copying is not. |

Everything else that was open has been settled or turned out to already exist: sidecar lyrics with syllable timing, sonic similarity through the standard endpoints, fast full-library sync, and a maintained media-controls crate.

