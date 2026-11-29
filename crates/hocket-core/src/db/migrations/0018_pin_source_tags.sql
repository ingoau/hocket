-- 0018: what the server's file looked like when a pin's track was
-- downloaded (size, suffix, content type, change markers: the stream
-- cache's source tag). A sync that finds the track's tag changed (the file
-- re-tagged, upgraded or replaced on the server) plans it again. NULL for
-- rows downloaded before this column existed, and for songs the mirror
-- doesn't hold: those are never compared.
ALTER TABLE pin_tracks ADD COLUMN source_tag TEXT;
