-- 0019: the identity's library goes (dedup links, Mixed playlists, the
-- Hocket library). What the Hocket library kept for accounts that can't keep
-- stars or adds themselves (anonymous YouTube Music) moves into the local
-- saved list, which never syncs.

DROP TABLE IF EXISTS links;

-- Mixed playlists were listed under the source 'hocket'; their songs named
-- their own accounts in track_source.
DELETE FROM playlist_tracks WHERE server_id = 'hocket';
DELETE FROM playlists WHERE server_id = 'hocket';
ALTER TABLE playlist_tracks DROP COLUMN track_source;

-- Songs starred or added on an account that can't keep them (anonymous
-- YouTube Music). A song neither starred nor added has no row. The mirror
-- lists one it lacks from `snapshot` (an api::Track as JSON), with
-- tracks.sync_gen = -1.
CREATE TABLE local_saved (
    server_id   TEXT NOT NULL,
    id          TEXT NOT NULL,
    starred     INTEGER NOT NULL DEFAULT 0,
    added       INTEGER NOT NULL DEFAULT 0,
    snapshot    TEXT,
    updated_at  REAL NOT NULL,
    PRIMARY KEY (server_id, id)
);

-- The Hocket library was a JSON list of records in saved_state under
-- 'library:<scope>'; its 'saved' records become rows (live ones only).
INSERT OR REPLACE INTO local_saved(server_id, id, starred, added, snapshot, updated_at)
SELECT
    json_extract(r.value, '$.body.data.track.source'),
    json_extract(r.value, '$.body.data.track.id'),
    COALESCE(json_extract(r.value, '$.body.data.starred'), 0),
    COALESCE(json_extract(r.value, '$.body.data.added'), 0),
    json_extract(r.value, '$.body.data.snapshot'),
    COALESCE(json_extract(r.value, '$.updatedAt'), 0)
FROM saved_state s, json_each(s.json) r
WHERE s.key LIKE 'library:%'
  AND json_valid(s.json)
  AND json_type(s.json) = 'array'
  AND json_extract(r.value, '$.body.type') = 'saved'
  AND NOT COALESCE(json_extract(r.value, '$.removed'), 0)
  AND (COALESCE(json_extract(r.value, '$.body.data.starred'), 0)
       OR COALESCE(json_extract(r.value, '$.body.data.added'), 0))
  AND json_extract(r.value, '$.body.data.track.source') IS NOT NULL
  AND json_extract(r.value, '$.body.data.track.id') IS NOT NULL
ORDER BY COALESCE(json_extract(r.value, '$.updatedAt'), 0);

DELETE FROM saved_state WHERE key LIKE 'library:%';
