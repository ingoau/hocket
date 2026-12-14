//! HTTP sources for the decoder: range requests streamed into a sparse
//! in-memory buffer that implements Symphonia's `MediaSource`, so seeking
//! works before the download finishes.
//!
//! The network is behind [`RangeFetcher`] so tests (and the simulation
//! harness) can serve bytes from memory with controlled pacing;
//! [`ReqwestFetcher`] is the real one. A downloader task on the tokio
//! runtime streams sequentially from wherever the reader wants to read; when
//! the reader seeks into an unbuffered region the current response is
//! abandoned and a new `Range` request starts there. Servers that ignore
//! `Range` (Navidrome's on-the-fly transcodes have no length and no ranges)
//! degrade to a sequential download the reader waits on.
//!
//! The whole file is held in memory for the life of the source; the stream
//! cache module is responsible for persisting anything across plays.
//!
//! A stalled server is not waited on forever: [`HttpReconnect`] drops the
//! response in flight and asks again from where the reader is (the engine
//! does that when play is pressed on a starved track), and a read that has
//! had no bytes for [`READ_GIVE_UP`] fails, so the player reports an error
//! instead of buffering without end.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Seek, SeekFrom};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures::{Future, Stream, StreamExt};
use parking_lot::{Condvar, Mutex};
use symphonia::core::io::MediaSource;
use tokio::sync::Notify;

/// Boxed future returned by fetchers.
pub type FetchFuture = Pin<Box<dyn Future<Output = Result<FetchResponse, FetchError>> + Send>>;
/// Boxed body stream.
pub type BodyStream = Pin<Box<dyn Stream<Item = Result<Bytes, FetchError>> + Send>>;

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum FetchError {
    #[error("http status {0}")]
    Status(u16),
    #[error("network: {0}")]
    Network(String),
    #[error("cancelled")]
    Cancelled,
}

/// One response to a `bytes=start-` request.
pub struct FetchResponse {
    /// Byte offset the body actually starts at: `start` for a 206, `0` when
    /// the server ignored the range.
    pub range_start: u64,
    /// Total resource length when known (`Content-Range` total or
    /// `Content-Length` for a full response).
    pub total_len: Option<u64>,
    /// Whether the server honours ranges (206 or `Accept-Ranges: bytes`).
    pub supports_ranges: bool,
    pub body: BodyStream,
}

/// The network seam for streamed audio.
pub trait RangeFetcher: Send + Sync + 'static {
    fn fetch(&self, url: String, headers: HashMap<String, String>, start: u64) -> FetchFuture;
}

/// A [`RangeFetcher`] behind offline mode's
/// [`OfflineGate`](crate::subsonic::transport::OfflineGate).
pub struct GatedFetcher {
    inner: Arc<dyn RangeFetcher>,
    gate: crate::subsonic::transport::OfflineGate,
}

impl GatedFetcher {
    pub fn new(
        inner: Arc<dyn RangeFetcher>,
        gate: crate::subsonic::transport::OfflineGate,
    ) -> Self {
        Self { inner, gate }
    }
}

impl RangeFetcher for GatedFetcher {
    fn fetch(&self, url: String, headers: HashMap<String, String>, start: u64) -> FetchFuture {
        let gate = self.gate.clone();
        let fut = self.inner.fetch(url, headers, start);
        let offline = || FetchError::Network("offline mode".into());
        Box::pin(async move {
            let mut resp = gate.guard(fut, offline).await?;
            resp.body = gate.guard_stream(resp.body, offline);
            Ok(resp)
        })
    }
}

/// Real fetcher over `reqwest`.
pub struct ReqwestFetcher {
    client: reqwest::Client,
}

impl ReqwestFetcher {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }
}

impl Default for ReqwestFetcher {
    fn default() -> Self {
        // Audio bytes as the server has them: ranges count those. A dead
        // host fails fast instead of waiting out the OS connect timeout, and
        // a redirect never carries the Subsonic token to another host (as
        // the core's own clients). HTTP/1.1 only, like the stream reader's
        // upstream: each read has a connection to itself.
        Self::new(
            reqwest::Client::builder()
                .http1_only()
                .no_gzip()
                .no_brotli()
                .connect_timeout(std::time::Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .tls_backend_preconfigured(crate::subsonic::transport::shared_tls(true))
                .build()
                .unwrap_or_default(),
        )
    }
}

impl RangeFetcher for ReqwestFetcher {
    fn fetch(&self, url: String, headers: HashMap<String, String>, start: u64) -> FetchFuture {
        let client = self.client.clone();
        Box::pin(async move {
            let mut req = client
                .get(&url)
                .header(reqwest::header::RANGE, format!("bytes={start}-"));
            for (k, v) in &headers {
                req = req.header(k.as_str(), v.as_str());
            }
            // `without_url`: stream URLs carry the auth token in the query.
            let resp = req
                .send()
                .await
                .map_err(|e| FetchError::Network(e.without_url().to_string()))?;
            let status = resp.status();
            if !status.is_success() {
                return Err(FetchError::Status(status.as_u16()));
            }
            let h = resp.headers();
            let content_range = h
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let content_length = resp.content_length();
            let accept_ranges = h
                .get(reqwest::header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.contains("bytes"))
                .unwrap_or(false);
            let (range_start, total_len, supports_ranges) = if status.as_u16() == 206 {
                let (s, total) = content_range
                    .as_deref()
                    .and_then(parse_content_range)
                    .unwrap_or((start, None));
                (s, total, true)
            } else {
                (0, content_length, accept_ranges)
            };
            let body = resp
                .bytes_stream()
                .map(|r| r.map_err(|e| FetchError::Network(e.without_url().to_string())));
            Ok(FetchResponse {
                range_start,
                total_len,
                supports_ranges,
                body: Box::pin(body),
            })
        })
    }
}

/// Parse `bytes 100-199/1000` (or `bytes 100-199/*`) → (start, total).
pub fn parse_content_range(v: &str) -> Option<(u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim();
    let (range, total) = rest.split_once('/')?;
    let (start, _end) = range.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let total = total.trim().parse::<u64>().ok();
    Some((start, total))
}

/// An in-memory fetcher for tests: serves `data` in `chunk` byte pieces
/// with an optional delay per chunk, honouring ranges or not.
pub struct MemoryFetcher {
    pub data: Arc<Vec<u8>>,
    pub chunk: usize,
    pub delay: Duration,
    pub ranges: bool,
    pub fail_status: Option<u16>,
    pub requests: Arc<Mutex<Vec<u64>>>,
}

impl MemoryFetcher {
    pub fn new(data: Vec<u8>) -> Self {
        Self {
            data: Arc::new(data),
            chunk: 4096,
            delay: Duration::ZERO,
            ranges: true,
            fail_status: None,
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl RangeFetcher for MemoryFetcher {
    fn fetch(&self, _url: String, _headers: HashMap<String, String>, start: u64) -> FetchFuture {
        let data = self.data.clone();
        let chunk = self.chunk.max(1);
        let delay = self.delay;
        let ranges = self.ranges;
        let fail = self.fail_status;
        self.requests.lock().push(start);
        Box::pin(async move {
            if let Some(code) = fail {
                return Err(FetchError::Status(code));
            }
            let from = if ranges {
                (start as usize).min(data.len())
            } else {
                0
            };
            let total = data.len() as u64;
            let stream = futures::stream::unfold(from, move |pos| {
                let data = data.clone();
                async move {
                    if pos >= data.len() {
                        return None;
                    }
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                    let end = (pos + chunk).min(data.len());
                    Some((Ok(Bytes::copy_from_slice(&data[pos..end])), end))
                }
            });
            Ok(FetchResponse {
                range_start: from as u64,
                total_len: Some(total),
                supports_ranges: ranges,
                body: Box::pin(stream),
            })
        })
    }
}

/// How far ahead of the reader the downloader keeps streaming before it is
/// willing to abandon a response for a seek elsewhere.
const READAHEAD_TOLERANCE: u64 = 512 * 1024;

/// A read that has waited this long without a byte at its position fails
/// (the decoder reports an error, the player retries or skips) instead of
/// waiting through the downloader's retries for ever.
pub const READ_GIVE_UP: Duration = Duration::from_secs(60);

#[derive(Default)]
struct State {
    /// Non-overlapping, non-adjacent-merged segments keyed by start offset.
    segments: BTreeMap<u64, Vec<u8>>,
    total: Option<u64>,
    /// Where the reader wants data next.
    want: u64,
    supports_ranges: Option<bool>,
    /// First response headers seen (or failed).
    opened: bool,
    error: Option<FetchError>,
    closed: bool,
    /// Downloader finished with nothing left to fetch.
    complete: bool,
    /// Drop the response in flight and fetch again from `want`
    /// ([`HttpReconnect`]).
    reconnect: bool,
    /// Bytes stored so far: a read waiting while they grow is not starved
    /// (a sequential download on its way to a seek).
    received: u64,
    /// The player is paused: a read waiting meanwhile doesn't give up.
    held: bool,
}

impl State {
    fn segment_at(&self, pos: u64) -> Option<(u64, &Vec<u8>)> {
        let (start, data) = self.segments.range(..=pos).next_back()?;
        if start + data.len() as u64 > pos {
            Some((*start, data))
        } else {
            None
        }
    }

    fn has(&self, pos: u64) -> bool {
        self.segment_at(pos).is_some()
    }

    /// First byte at or after `pos` that isn't buffered, or `None` when
    /// everything from `pos` to the end is present.
    fn first_gap_from(&self, pos: u64) -> Option<u64> {
        let mut p = pos;
        loop {
            match self.total {
                Some(t) if p >= t => return None,
                _ => {}
            }
            match self.segment_at(p) {
                Some((start, data)) => p = start + data.len() as u64,
                None => return Some(p),
            }
        }
    }

    fn append(&mut self, pos: u64, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // Extend an adjacent previous segment if there is one.
        if let Some((start, data)) = self.segments.range_mut(..=pos).next_back() {
            let end = *start + data.len() as u64;
            if end == pos {
                data.extend_from_slice(bytes);
                let new_end = end + bytes.len() as u64;
                let start = *start;
                self.merge_following(start, new_end);
                return;
            }
            if end > pos {
                // Overlap with existing data: keep what we have, add the rest.
                let skip = (end - pos) as usize;
                if skip >= bytes.len() {
                    return;
                }
                let start = *start;
                self.append(end, &bytes[skip..]);
                let _ = start;
                return;
            }
        }
        self.segments.insert(pos, bytes.to_vec());
        self.merge_following(pos, pos + bytes.len() as u64);
    }

    fn merge_following(&mut self, start: u64, end: u64) {
        // Absorb any segment that starts inside [start, end].
        while let Some((&next_start, _)) = self.segments.range((start + 1)..=end).next() {
            let next = self.segments.remove(&next_start).expect("exists");
            let cur = self.segments.get_mut(&start).expect("exists");
            let cur_end = start + cur.len() as u64;
            if next_start + next.len() as u64 > cur_end {
                let skip = (cur_end - next_start) as usize;
                cur.extend_from_slice(&next[skip..]);
            }
        }
    }
}

struct Shared {
    state: Mutex<State>,
    data_ready: Condvar,
    wake_downloader: Notify,
}

/// A seekable, blocking reader over a streamed HTTP resource.
pub struct HttpSource {
    shared: Arc<Shared>,
    pos: u64,
    give_up: Duration,
    _task: tokio::task::JoinHandle<()>,
}

/// Restarts a source's download where its reader is: the connection in
/// flight may be dead (a stalled server) and a fresh one is cheap. Cheap to
/// clone; outlives the source harmlessly.
#[derive(Clone)]
pub struct HttpReconnect(std::sync::Weak<Shared>);

impl HttpReconnect {
    /// Drop the response in flight, unless the reader has the bytes it
    /// wants next, and fetch again from there.
    pub fn reconnect(&self) {
        let Some(shared) = self.0.upgrade() else {
            return;
        };
        let mut st = shared.state.lock();
        if st.closed || st.complete || st.has(st.want) {
            return;
        }
        st.reconnect = true;
        drop(st);
        shared.wake_downloader.notify_one();
    }

    /// The player is paused (`true`) or plays again: a read left waiting
    /// while paused doesn't give up (the listener may come back to it).
    pub fn hold(&self, held: bool) {
        if let Some(shared) = self.0.upgrade() {
            shared.state.lock().held = held;
        }
    }
}

impl std::fmt::Debug for HttpReconnect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HttpReconnect")
    }
}

impl HttpSource {
    /// Open the resource: starts the downloader on `runtime` and blocks the
    /// calling (decode) thread until the first response headers arrive, so
    /// `byte_len` is known before probing. Fails on a non-2xx first response.
    pub fn open(
        fetcher: Arc<dyn RangeFetcher>,
        runtime: tokio::runtime::Handle,
        url: String,
        headers: HashMap<String, String>,
        timeout: Duration,
    ) -> io::Result<HttpSource> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            data_ready: Condvar::new(),
            wake_downloader: Notify::new(),
        });
        let task = runtime.spawn(downloader(shared.clone(), fetcher, url, headers));
        let deadline = std::time::Instant::now() + timeout;
        {
            let mut st = shared.state.lock();
            while !st.opened {
                if shared.data_ready.wait_until(&mut st, deadline).timed_out() {
                    st.closed = true;
                    shared.wake_downloader.notify_one();
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "no response from server",
                    ));
                }
            }
            // Only the first request failing fails the open: once headers
            // arrived (`supports_ranges` is set), a later fetch's error is
            // the reader's to surface, even when it lands before we wake.
            if let Some(e) = st.error.clone().filter(|_| st.supports_ranges.is_none()) {
                st.closed = true;
                shared.wake_downloader.notify_one();
                return Err(io::Error::other(e.to_string()));
            }
        }
        Ok(HttpSource {
            shared,
            pos: 0,
            give_up: READ_GIVE_UP,
            _task: task,
        })
    }

    /// How long a read waits without a byte before it fails (tests).
    pub fn with_give_up(mut self, d: Duration) -> Self {
        self.give_up = d;
        self
    }

    /// A handle that restarts this source's download.
    pub fn reconnector(&self) -> HttpReconnect {
        HttpReconnect(Arc::downgrade(&self.shared))
    }

    pub fn total_len(&self) -> Option<u64> {
        self.shared.state.lock().total
    }

    /// Bytes buffered contiguously from `pos`.
    pub fn buffered_from(&self, pos: u64) -> u64 {
        let st = self.shared.state.lock();
        st.segment_at(pos)
            .map(|(s, d)| s + d.len() as u64 - pos)
            .unwrap_or(0)
    }

    pub fn is_complete(&self) -> bool {
        self.shared.state.lock().complete
    }
}

impl std::fmt::Debug for HttpSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpSource")
            .field("pos", &self.pos)
            .field("total", &self.total_len())
            .finish()
    }
}

impl Drop for HttpSource {
    fn drop(&mut self) {
        self.shared.state.lock().closed = true;
        self.shared.wake_downloader.notify_one();
        self._task.abort();
    }
}

/// What the downloader should do next.
enum Next {
    Fetch(u64),
    Done,
    Closed,
}

fn plan_next(shared: &Shared) -> Next {
    let mut st = shared.state.lock();
    if st.closed {
        return Next::Closed;
    }
    let ranges_ok = st.supports_ranges.unwrap_or(true);
    let want = if ranges_ok { st.want } else { 0 };
    let gap = if ranges_ok {
        st.first_gap_from(want).or_else(|| st.first_gap_from(0))
    } else {
        st.first_gap_from(0)
    };
    match gap {
        Some(g) => Next::Fetch(g),
        None => {
            st.complete = true;
            st.opened = true;
            shared.data_ready.notify_all();
            Next::Done
        }
    }
}

/// Record a fetch failure. Returns `true` when the downloader should stop
/// (the very first request failed, so `open` reports the error).
fn record_fetch_error(shared: &Shared, e: FetchError) -> bool {
    let mut st = shared.state.lock();
    let first = !st.opened;
    st.error = Some(e);
    st.opened = true;
    shared.data_ready.notify_all();
    first
}

fn record_headers(shared: &Shared, resp: &FetchResponse) {
    let mut st = shared.state.lock();
    if let Some(t) = resp.total_len {
        st.total = Some(t);
    }
    st.supports_ranges = Some(resp.supports_ranges);
    st.opened = true;
    st.error = None;
    shared.data_ready.notify_all();
}

/// Whether the reader has moved somewhere this response won't reach soon,
/// or a reconnect was asked for. `None` when the source was closed.
fn should_abandon(shared: &Shared, pos: u64) -> Option<bool> {
    let mut st = shared.state.lock();
    if st.closed {
        return None;
    }
    if std::mem::take(&mut st.reconnect) {
        tracing::info!(target: "hocket::audio::http", at = pos, want = st.want, "dropping the server's response and asking again");
        return Some(true);
    }
    let want = st.want;
    let ranges_ok = st.supports_ranges.unwrap_or(true);
    let far = want < pos || want > pos + READAHEAD_TOLERANCE;
    Some(ranges_ok && far && !st.has(want))
}

/// Store a chunk; `false` when the source was closed meanwhile.
fn store_chunk(shared: &Shared, pos: u64, bytes: &[u8]) -> bool {
    let mut st = shared.state.lock();
    if st.closed {
        return false;
    }
    st.append(pos, bytes);
    st.received += bytes.len() as u64;
    shared.data_ready.notify_all();
    true
}

fn record_body_end(shared: &Shared, pos: u64) {
    let mut st = shared.state.lock();
    if st.total.is_none() {
        st.total = Some(pos);
    }
    shared.data_ready.notify_all();
}

fn is_closed(shared: &Shared) -> bool {
    shared.state.lock().closed
}

/// Marks the state closed and wakes readers when the downloader task ends,
/// however it ends: completion, an error return, task cancellation (engine
/// stop) or runtime shutdown. Without this, a decoder blocked in `read`
/// would wait forever once the downloader is gone.
struct CloseGuard(Arc<Shared>);

impl Drop for CloseGuard {
    fn drop(&mut self) {
        self.0.state.lock().closed = true;
        self.0.data_ready.notify_all();
    }
}

/// Errors that can never succeed on retry: the fetch was cancelled because
/// the downloader or runtime is being torn down. Waiting through them is
/// pointless — the downloader is never coming back.
fn is_final_fetch_error(e: &FetchError) -> bool {
    matches!(e, FetchError::Cancelled)
}

async fn downloader(
    shared: Arc<Shared>,
    fetcher: Arc<dyn RangeFetcher>,
    url: String,
    headers: HashMap<String, String>,
) {
    let _close_on_exit = CloseGuard(shared.clone());
    loop {
        let start = match plan_next(&shared) {
            Next::Fetch(s) => s,
            Next::Done | Next::Closed => return,
        };
        shared.state.lock().reconnect = false;
        // A reconnect asked for while the fetch is still opening starts it
        // over too (the old one may never answer).
        let fetched = {
            let fetch = fetcher.fetch(url.clone(), headers.clone(), start);
            tokio::pin!(fetch);
            let mut woken = false;
            let r = loop {
                tokio::select! {
                    r = &mut fetch => break Some(r),
                    _ = shared.wake_downloader.notified() => {
                        let mut st = shared.state.lock();
                        if st.closed {
                            return;
                        }
                        if std::mem::take(&mut st.reconnect) {
                            break None;
                        }
                        woken = true;
                    }
                }
            };
            if woken {
                // A seek meanwhile: the body loop below weighs it.
                shared.wake_downloader.notify_one();
            }
            r
        };
        let Some(fetched) = fetched else {
            tracing::info!(target: "hocket::audio::http", at = start, "the server has not answered; asking again");
            continue;
        };
        let mut resp = match fetched {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(target: "hocket::audio::http", error = %e, "fetch failed");
                let final_error = is_final_fetch_error(&e);
                if record_fetch_error(&shared, e) || final_error {
                    // Either `open` reports the error itself, or retrying is
                    // pointless: the exit guard marks the state closed and
                    // wakes any reader waiting on us.
                    return;
                }
                // Mid-stream failure: back off and retry from the same gap.
                tokio::time::sleep(Duration::from_millis(500)).await;
                if is_closed(&shared) {
                    return;
                }
                continue;
            }
        };
        let mut pos = resp.range_start;
        record_headers(&shared, &resp);
        loop {
            let chunk = tokio::select! {
                c = resp.body.next() => c,
                _ = shared.wake_downloader.notified() => {
                    match should_abandon(&shared, pos) {
                        None => return,
                        Some(true) => break,
                        Some(false) => continue,
                    }
                }
            };
            match chunk {
                Some(Ok(bytes)) => {
                    if !store_chunk(&shared, pos, &bytes) {
                        return;
                    }
                    pos += bytes.len() as u64;
                }
                Some(Err(e)) => {
                    // Not final even when cancelled: the stream reader also
                    // cancels handles it evicts as idle (a long pause), and
                    // a fresh fetch recovers from that. After a real stop the
                    // refetch itself fails as cancelled and ends us.
                    tracing::warn!(target: "hocket::audio::http", error = %e, "body stream error");
                    break;
                }
                None => {
                    record_body_end(&shared, pos);
                    break;
                }
            }
        }
    }
}

impl Read for HttpSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut st = self.shared.state.lock();
        let mut since = std::time::Instant::now();
        let mut received = st.received;
        loop {
            if let Some((start, data)) = st.segment_at(self.pos) {
                let off = (self.pos - start) as usize;
                let n = buf.len().min(data.len() - off);
                buf[..n].copy_from_slice(&data[off..off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if let Some(t) = st.total {
                if self.pos >= t {
                    return Ok(0);
                }
            }
            if let Some(e) = &st.error {
                if is_final_fetch_error(e) {
                    // The fetch was cancelled (engine stop, runtime shutdown)
                    // and the downloader is gone: surface instead of waiting.
                    return Err(io::Error::other(e.to_string()));
                }
            }
            if st.closed {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "source closed"));
            }
            if st.complete {
                return Ok(0);
            }
            if st.want != self.pos {
                st.want = self.pos;
                self.shared.wake_downloader.notify_one();
            }
            if let Some(e) = &st.error {
                // Transient errors are being retried; only surface after the
                // downloader gives up (it sets `closed`). Keep waiting.
                tracing::debug!(target: "hocket::audio::http", error = %e, "waiting through fetch error");
            }
            if st.received != received || st.held {
                // Bytes are arriving (elsewhere), or nobody is listening.
                received = st.received;
                since = std::time::Instant::now();
            }
            if since.elapsed() >= self.give_up {
                // The server stopped sending and the retries got nothing:
                // fail visibly rather than buffer for ever.
                let error = st.error.as_ref().map(|e| e.to_string());
                tracing::info!(target: "hocket::audio::http", at = self.pos, ?error, "no data from the server; giving up");
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    match error {
                        Some(e) => format!("no data from the server ({e})"),
                        None => "no data from the server".to_string(),
                    },
                ));
            }
            self.shared
                .data_ready
                .wait_for(&mut st, Duration::from_millis(200));
        }
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new = match pos {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(d) => self
                .pos
                .checked_add_signed(d)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?,
            SeekFrom::End(d) => {
                let total = self
                    .total_len()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "length unknown"))?;
                total.checked_add_signed(d).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "seek before start")
                })?
            }
        };
        self.pos = new;
        let mut st = self.shared.state.lock();
        if !st.has(new) && st.want != new {
            st.want = new;
            self.shared.wake_downloader.notify_one();
        }
        Ok(new)
    }
}

impl MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn reads_sequentially_and_reports_length() {
        let rt = runtime();
        let bytes = data(100_000);
        let fetcher = Arc::new(MemoryFetcher::new(bytes.clone()));
        let mut src = HttpSource::open(
            fetcher,
            rt.handle().clone(),
            "http://x/a".into(),
            HashMap::new(),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(src.byte_len(), Some(100_000));
        assert!(src.is_seekable());
        let mut out = Vec::new();
        src.read_to_end(&mut out).unwrap();
        assert_eq!(out, bytes);
    }

    #[test]
    fn seeking_ahead_of_the_download_issues_a_range_request() {
        let rt = runtime();
        let bytes = data(2_000_000);
        let fetcher = MemoryFetcher {
            chunk: 1024,
            delay: Duration::from_millis(2),
            ..MemoryFetcher::new(bytes.clone())
        };
        let requests = fetcher.requests.clone();
        let mut src = HttpSource::open(
            Arc::new(fetcher),
            rt.handle().clone(),
            "http://x/a".into(),
            HashMap::new(),
            Duration::from_secs(5),
        )
        .unwrap();
        // The tail is far beyond what the slow download has reached.
        src.seek(SeekFrom::Start(1_900_000)).unwrap();
        let mut tail = vec![0u8; 4096];
        src.read_exact(&mut tail).unwrap();
        assert_eq!(tail, &bytes[1_900_000..1_904_096]);
        let reqs = requests.lock().clone();
        assert!(
            reqs.iter().any(|&s| (1_500_000..=1_900_000).contains(&s)),
            "{reqs:?}"
        );
        // Going back to the start reads what was buffered before the seek.
        src.seek(SeekFrom::Start(0)).unwrap();
        let mut head = vec![0u8; 512];
        src.read_exact(&mut head).unwrap();
        assert_eq!(head, &bytes[..512]);
        assert_eq!(src.seek(SeekFrom::End(-10)).unwrap(), 1_999_990);
        let mut end = Vec::new();
        src.read_to_end(&mut end).unwrap();
        assert_eq!(end, &bytes[1_999_990..]);
    }

    #[test]
    fn servers_without_ranges_degrade_to_sequential_waiting() {
        let rt = runtime();
        let bytes = data(300_000);
        let fetcher = MemoryFetcher {
            chunk: 8192,
            delay: Duration::from_millis(1),
            ranges: false,
            ..MemoryFetcher::new(bytes.clone())
        };
        let requests = fetcher.requests.clone();
        let mut src = HttpSource::open(
            Arc::new(fetcher),
            rt.handle().clone(),
            "http://x/a".into(),
            HashMap::new(),
            Duration::from_secs(5),
        )
        .unwrap();
        src.seek(SeekFrom::Start(250_000)).unwrap();
        let mut buf = vec![0u8; 100];
        src.read_exact(&mut buf).unwrap();
        assert_eq!(buf, &bytes[250_000..250_100]);
        // Everything before was fetched on the way (no extra range requests).
        assert_eq!(src.buffered_from(0), 250_100.max(src.buffered_from(0)));
        assert!(requests.lock().len() <= 2, "{:?}", requests.lock());
    }

    #[test]
    fn http_errors_fail_open() {
        let rt = runtime();
        let fetcher = MemoryFetcher {
            fail_status: Some(403),
            ..MemoryFetcher::new(data(10))
        };
        let err = HttpSource::open(
            Arc::new(fetcher),
            rt.handle().clone(),
            "http://x/a".into(),
            HashMap::new(),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(err.to_string().contains("403"), "{err}");
    }

    /// Serves one chunk, then the body fails as cancelled and every further
    /// fetch returns `Cancelled` too — as when the stream reader stops.
    struct CancelFetcher {
        data: Arc<Vec<u8>>,
        chunk: usize,
        requests: Arc<Mutex<Vec<u64>>>,
    }

    impl RangeFetcher for CancelFetcher {
        fn fetch(
            &self,
            _url: String,
            _headers: HashMap<String, String>,
            start: u64,
        ) -> FetchFuture {
            let data = self.data.clone();
            let chunk = self.chunk;
            let requests = self.requests.clone();
            self.requests.lock().push(start);
            Box::pin(async move {
                if requests.lock().len() > 1 {
                    return Err(FetchError::Cancelled);
                }
                let end = (start as usize + chunk).min(data.len());
                let first = Bytes::copy_from_slice(&data[start as usize..end]);
                let stream = futures::stream::once(async move { Ok(first) })
                    .chain(futures::stream::once(async { Err(FetchError::Cancelled) }));
                Ok(FetchResponse {
                    range_start: start,
                    total_len: Some(data.len() as u64),
                    supports_ranges: true,
                    body: Box::pin(stream),
                })
            })
        }
    }

    #[test]
    fn cancelled_fetch_surfaces_from_read_instead_of_waiting() {
        let rt = runtime();
        let bytes = data(100_000);
        let fetcher = CancelFetcher {
            data: Arc::new(bytes),
            chunk: 4096,
            requests: Arc::new(Mutex::new(Vec::new())),
        };
        let requests = fetcher.requests.clone();
        let mut src = HttpSource::open(
            Arc::new(fetcher),
            rt.handle().clone(),
            "http://x/a".into(),
            HashMap::new(),
            Duration::from_secs(5),
        )
        .unwrap();
        let mut first = vec![0u8; 4096];
        src.read_exact(&mut first).unwrap();
        // The body was cancelled after the first chunk: this must not hang.
        let mut next = vec![0u8; 16];
        let err = src.read(&mut next).unwrap_err();
        assert!(err.to_string().contains("cancelled"), "{err}");
        // A cancelled body is retried once (an idle-evicted handle recovers
        // that way); the refetch failing as cancelled ends the downloader.
        let made = requests.lock().clone();
        assert_eq!(made.len(), 2, "{made:?}");
    }

    /// Serves the first chunk, then the body stalls forever.
    struct StallFetcher {
        data: Arc<Vec<u8>>,
        chunk: usize,
    }

    impl RangeFetcher for StallFetcher {
        fn fetch(
            &self,
            _url: String,
            _headers: HashMap<String, String>,
            start: u64,
        ) -> FetchFuture {
            let data = self.data.clone();
            let chunk = self.chunk;
            Box::pin(async move {
                let end = (start as usize + chunk).min(data.len());
                let first = Bytes::copy_from_slice(&data[start as usize..end]);
                let stream = futures::stream::once(async move { Ok(first) })
                    .chain(futures::stream::pending());
                Ok(FetchResponse {
                    range_start: start,
                    total_len: Some(data.len() as u64),
                    supports_ranges: true,
                    body: Box::pin(stream),
                })
            })
        }
    }

    #[test]
    fn runtime_shutdown_wakes_a_blocked_decoder() {
        let rt = runtime();
        let bytes = data(100_000);
        let fetcher = StallFetcher {
            data: Arc::new(bytes),
            chunk: 4096,
        };
        let mut src = HttpSource::open(
            Arc::new(fetcher),
            rt.handle().clone(),
            "http://x/a".into(),
            HashMap::new(),
            Duration::from_secs(5),
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let res = src.read_to_end(&mut out).map(|_| out.len());
            let _ = tx.send(res);
        });
        // Let the decoder consume the first chunk and block on the stall.
        std::thread::sleep(Duration::from_millis(200));
        // Engine stop / runtime shutdown cancels the downloader mid-fetch.
        drop(rt);
        let res = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("decoder thread did not exit");
        let err = res.unwrap_err();
        assert!(
            err.to_string().contains("source closed"),
            "unexpected error: {err}"
        );
    }

    /// Issue #215: a read the server has stopped feeding fails after the
    /// give-up time instead of waiting for ever.
    #[test]
    fn a_starved_read_gives_up() {
        let rt = runtime();
        let fetcher = StallFetcher {
            data: Arc::new(data(100_000)),
            chunk: 4096,
        };
        let mut src = HttpSource::open(
            Arc::new(fetcher),
            rt.handle().clone(),
            "http://x/a".into(),
            HashMap::new(),
            Duration::from_secs(5),
        )
        .unwrap()
        .with_give_up(Duration::from_millis(300));
        // Held (paused), it waits on.
        let hold = src.reconnector();
        hold.hold(true);
        let mut buf = vec![0u8; 4096];
        src.read_exact(&mut buf).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = tx.send((src.read_to_end(&mut out), out.len()));
        });
        assert!(rx.recv_timeout(Duration::from_millis(700)).is_err());
        hold.hold(false);
        let started = std::time::Instant::now();
        let (res, n) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let err = res.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{err}");
        assert_eq!(n, 0);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// A reconnect drops the stalled response and asks again from the
    /// reader's position.
    #[test]
    fn reconnect_asks_again_from_the_read_position() {
        let rt = runtime();
        let calls = Arc::new(Mutex::new(Vec::new()));
        struct Recording {
            inner: StallFetcher,
            calls: Arc<Mutex<Vec<u64>>>,
        }
        impl RangeFetcher for Recording {
            fn fetch(&self, url: String, h: HashMap<String, String>, start: u64) -> FetchFuture {
                self.calls.lock().push(start);
                self.inner.fetch(url, h, start)
            }
        }
        let fetcher = Recording {
            inner: StallFetcher {
                data: Arc::new(data(100_000)),
                chunk: 4096,
            },
            calls: calls.clone(),
        };
        let mut src = HttpSource::open(
            Arc::new(fetcher),
            rt.handle().clone(),
            "http://x/a".into(),
            HashMap::new(),
            Duration::from_secs(5),
        )
        .unwrap();
        let mut buf = vec![0u8; 4096];
        src.read_exact(&mut buf).unwrap();
        let kick = src.reconnector();
        let shared = src.shared.clone();
        std::thread::spawn(move || {
            // Once the reader waits at 4096 (a reconnect before that, with
            // what it wants buffered, does nothing).
            while shared.state.lock().want != 4096 {
                std::thread::sleep(Duration::from_millis(5));
            }
            kick.reconnect();
        });
        // Each reconnected response brings another 4 KiB.
        src.read_exact(&mut buf).unwrap();
        assert_eq!(&*calls.lock(), &[0, 4096]);
    }

    #[test]
    fn content_range_parsing() {
        assert_eq!(
            parse_content_range("bytes 100-199/1000"),
            Some((100, Some(1000)))
        );
        assert_eq!(parse_content_range("bytes 5-9/*"), Some((5, None)));
        assert_eq!(parse_content_range("items 1-2/3"), None);
        assert_eq!(parse_content_range("bytes x-2/3"), None);
    }

    #[test]
    fn segment_bookkeeping_merges_adjacent_and_overlapping_data() {
        let mut st = State::default();
        st.append(0, &[1, 2, 3]);
        st.append(3, &[4, 5]);
        assert_eq!(st.segments.len(), 1);
        assert_eq!(st.segments[&0], vec![1, 2, 3, 4, 5]);
        st.append(10, &[7, 8]);
        st.append(5, &[6, 6, 6, 6, 6, 9, 9]);
        assert_eq!(st.segments.len(), 1, "{:?}", st.segments);
        assert_eq!(st.segments[&0], vec![1, 2, 3, 4, 5, 6, 6, 6, 6, 6, 9, 9]);
        st.append(2, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(st.segments[&0].len(), 15);
        assert_eq!(st.first_gap_from(0), Some(15));
        st.total = Some(15);
        assert_eq!(st.first_gap_from(0), None);
        assert!(st.has(14) && !st.has(15));
    }
}
