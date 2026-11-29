-- 0018: what the server's file looked like when a pin's track was
-- downloaded (size, suffix, content type: `pin_tracks.source_tag`). A sync
-- that finds the track's file changed (upgraded or replaced on the server)
-- marks the finished row `refresh` = 1: it stays `done` and playable while
-- a download job fetches the new file and swaps it in (2 = being fetched).
-- NULL tags (rows downloaded before this column existed, songs the mirror
-- doesn't hold) are never compared.
--
-- `missing_since` / `missing_syncs`: when a sync first found the pinned
-- track missing from the server's library, and in how many syncs since. The
-- row and its file go only after it stayed missing long enough.
ALTER TABLE pin_tracks ADD COLUMN source_tag TEXT;
ALTER TABLE pin_tracks ADD COLUMN refresh INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pin_tracks ADD COLUMN missing_since REAL;
ALTER TABLE pin_tracks ADD COLUMN missing_syncs INTEGER NOT NULL DEFAULT 0;
