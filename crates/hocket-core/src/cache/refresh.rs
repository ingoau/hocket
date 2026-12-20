//! Explicit refreshes bypass positive and negative hits. Keep each old
//! entry usable until its replacement is ready, including through a hold.
use super::*;
use crate::api::JobKind;
use crate::jobs::{JobContext, JobError, JobResult, JobRunner, JobSpec};
use futures::future::BoxFuture;
use std::collections::BTreeSet;

impl Caches {
    /// Artist pages serve their last answer offline and revalidate stale
    /// details and top songs when opened. Similar songs are already live.
    pub(crate) fn expire_artist_info(&self, source: &str) -> DbResult<()> {
        self.db.with_conn(|c| {
            c.execute(
                "UPDATE metadata_cache SET fetched_at = ?2 WHERE server_id = ?1
                 AND (key LIKE 'artistInfo:%' OR key LIKE 'artistTopSongs:%' OR key LIKE 'albumInfo:%')",
                params![source, f64::MIN],
            )?;
            Ok(())
        })
    }

    /// Old paths stay valid even if the job is paused or deferred.
    pub(crate) fn take_retired_images(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.inner.retired_images.lock())
    }

    /// A crash can leave both the previous cover and a replacement that
    /// had not yet been recorded. Run before recovering the interrupted job.
    pub(crate) fn sweep_interrupted_artwork(&self, source: &str) -> DbResult<()> {
        let live: BTreeSet<PathBuf> = self.db.with_conn(|c| {
            let mut st = c.prepare_cached("SELECT path FROM image_cache WHERE server_id = ?1")?;
            let rows = st.query_map([source], |r| r.get::<_, String>(0).map(PathBuf::from))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        if let Ok(dir) = std::fs::read_dir(self.images_dir(source)) {
            for entry in dir.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "img") && !live.contains(&path) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn artwork_refresh(&self, source: &str, sizes: &[u32]) -> DbResult<JobSpec> {
        self.inner
            .image_missing
            .lock()
            .retain(|(s, _, _)| s != source);
        let mut images: BTreeSet<(String, u32)> = self.db.with_conn(|c| {
            let mut st =
                c.prepare_cached("SELECT image_id, size FROM image_cache WHERE server_id = ?1")?;
            let rows = st.query_map([source], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        for (owner, id) in self.kept_covers()? {
            if owner == source {
                images.extend(sizes.iter().map(|size| (id.clone(), snap_size(*size))));
            }
        }
        let items = images
            .into_iter()
            .map(|pair| serde_json::to_string(&pair))
            .collect::<Result<_, _>>()?;
        Ok(JobSpec::new(JobKind::ArtworkPrefetch, "Refresh artwork")
            .payload(serde_json::to_string(source)?)
            .items(items))
    }

    pub(crate) fn lyrics_refresh(&self, source: &str) -> DbResult<JobSpec> {
        let items = self.db.with_conn(|c| {
            let mut st = c.prepare_cached(
                "SELECT track_id FROM lyrics_cache WHERE server_id = ?1
                 UNION SELECT track_id FROM pin_tracks WHERE server_id = ?1 AND state = 'done'",
            )?;
            let rows = st.query_map([source], |r| r.get(0))?;
            Ok(rows.collect::<Result<Vec<String>, _>>()?)
        })?;
        Ok(JobSpec::new(JobKind::LyricsPrefetch, "Refresh lyrics")
            .payload(serde_json::to_string(source)?)
            .items(items))
    }

    async fn refresh_item(
        &self,
        provider: Arc<dyn Provider>,
        kind: JobKind,
        item: &str,
    ) -> Result<(), CacheError> {
        match kind {
            JobKind::ArtworkPrefetch => {
                let (id, size): (String, u32) = serde_json::from_str(item)?;
                self.resolve_artwork(provider, &id, size, true).await?;
            }
            JobKind::LyricsPrefetch => {
                let entries = provider.lyrics(item).await?;
                let raw: Vec<crate::lyrics::raw::StructuredLyrics> =
                    serde_json::from_value(serde_json::to_value(entries)?)?;
                let source = provider.source();
                self.store_server_lyrics(source, item, &raw)?;
                // Revalidate optional external lyrics on use through the
                // usual consent-aware path, keeping good offline copies.
                self.db.with_conn(|c| {
                    c.execute("UPDATE lyrics_cache SET fetched_at = ?3 WHERE server_id = ?1 AND track_id = ?2 AND source = 'external'",
                        params![source, item, f64::MIN])?;
                    Ok(())
                })?;
                if self.lyrics_get_any(source, item)?.is_none() {
                    self.set_has_lyrics(source, item, false)?;
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    pub(super) fn store_server_lyrics(
        &self,
        source: &str,
        id: &str,
        raw: &[crate::lyrics::raw::StructuredLyrics],
    ) -> Result<(), CacheError> {
        match crate::lyrics::adapt_list(id, raw, LyricsSource::Server) {
            Some(l) => self.lyrics_put(source, id, &l),
            None => self.lyrics_put_none(source, id, LyricsSource::Server),
        }
    }
}

pub(crate) struct RefreshRunner(pub Caches, pub Arc<dyn Provider>);

impl JobRunner for RefreshRunner {
    fn run(&self, ctx: JobContext) -> BoxFuture<'static, JobResult<()>> {
        let caches = self.0.account_scoped();
        let provider = self.1.clone();
        Box::pin(async move {
            if serde_json::from_str::<String>(&ctx.payload).as_deref().ok()
                != Some(provider.source())
            {
                return Err(JobError::Cancelled);
            }
            let cancel = ctx.cancel_token();
            for item in ctx.pending_items()? {
                ctx.checkpoint().await?;
                let result = tokio::select! {
                    _ = cancel.cancelled() => return Err(JobError::Cancelled),
                    r = caches.refresh_item(provider.clone(), ctx.kind, &item.item) => r,
                };
                match result {
                    Ok(()) => ctx.item_done(item.seq)?,
                    Err(e) => {
                        ctx.checkpoint().await?;
                        ctx.item_failed(item.seq, &e.to_string())?;
                    }
                }
            }
            Ok(())
        })
    }
}
