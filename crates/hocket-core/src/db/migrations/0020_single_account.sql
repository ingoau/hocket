-- 0020: one account per install. The account kept is the Navidrome one with
-- the highest priority (lowest number), or else the highest-priority
-- account; every other account goes with its rows. Rows name their account
-- by its source (a Navidrome account's id, `ytm` for YouTube Music) or, for
-- the account's own bookkeeping, by its id. Rows under the empty server id
-- belong to no account and stay. The dropped accounts' downloaded, cached
-- and image files are removed at the next start (`Actor::start`).
--
-- `accounts.priority` stays in the schema (the version-10 restore writes it)
-- but nothing reads it any more.

CREATE TEMP TABLE keep_account AS
    SELECT id, CASE kind WHEN 'youtubeMusic' THEN 'ytm' ELSE id END AS source
    FROM accounts
    ORDER BY (kind = 'navidrome') DESC, priority ASC, created_at ASC
    LIMIT 1;

-- The server ids that stay: the kept account's id and source, and ''.
-- Without any account nothing is dropped.
CREATE TEMP TABLE keep_server AS
    SELECT id AS server_id FROM keep_account
    UNION SELECT source FROM keep_account
    UNION SELECT '';

CREATE TEMP TABLE drop_server AS
    SELECT DISTINCT server_id FROM (
        SELECT server_id FROM tracks
        UNION SELECT server_id FROM albums
        UNION SELECT server_id FROM artists
        UNION SELECT server_id FROM genres
        UNION SELECT server_id FROM playlists
        UNION SELECT server_id FROM playlist_tracks
        UNION SELECT server_id FROM play_history
        UNION SELECT server_id FROM outbox
        UNION SELECT server_id FROM pins
        UNION SELECT server_id FROM pin_tracks
        UNION SELECT server_id FROM cache_entries
        UNION SELECT server_id FROM cache_signals
        UNION SELECT server_id FROM lyrics_cache
        UNION SELECT server_id FROM lyrics_search
        UNION SELECT server_id FROM image_cache
        UNION SELECT server_id FROM metadata_cache
        UNION SELECT server_id FROM automix_records
        UNION SELECT server_id FROM catalogue
        UNION SELECT server_id FROM local_saved
        UNION SELECT server_id FROM capabilities
        UNION SELECT id FROM accounts
    )
    WHERE EXISTS (SELECT 1 FROM keep_account)
      AND server_id NOT IN (SELECT server_id FROM keep_server);

DELETE FROM play_relays WHERE history_id IN
    (SELECT id FROM play_history WHERE server_id IN (SELECT server_id FROM drop_server));
DELETE FROM tracks WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM albums WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM artists WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM genres WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM playlist_tracks WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM playlists WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM play_history WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM outbox WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM pin_tracks WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM pins WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM cache_entries WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM cache_signals WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM lyrics_cache WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM lyrics_search WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM image_cache WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM metadata_cache WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM automix_records WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM catalogue WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM local_saved WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM capabilities WHERE server_id IN (SELECT server_id FROM drop_server);
DELETE FROM accounts WHERE id IN (SELECT server_id FROM drop_server);

-- Their syncs and downloads, with what those jobs raised.
CREATE TEMP TABLE drop_job AS
    SELECT id FROM jobs
    WHERE COALESCE(json_extract(payload, '$.serverId'), json_extract(payload, '$.accountId'))
        IN (SELECT server_id FROM drop_server);
DELETE FROM problems WHERE job_id IN (SELECT id FROM drop_job);
DELETE FROM job_items WHERE job_id IN (SELECT id FROM drop_job);
DELETE FROM jobs WHERE id IN (SELECT id FROM drop_job);

-- Their sync cursors and the version-10 restore's download replans.
DELETE FROM saved_state WHERE key IN
    (SELECT 'sync:' || server_id FROM drop_server
     UNION SELECT 'restore:v10:replan:' || server_id FROM drop_server);

DROP TABLE drop_job;
DROP TABLE drop_server;
DROP TABLE keep_server;
DROP TABLE keep_account;
