-- 0021: index tracks by cover id, so artwork asks for a song's cover can find
-- its album's (covers are fetched and kept per album, not per song) and
-- `cover_source` finds the account without scanning every track.
CREATE INDEX IF NOT EXISTS idx_tracks_cover ON tracks(cover_art);
