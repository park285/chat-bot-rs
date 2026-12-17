DELETE FROM session_catalog_index
WHERE rowid IN (SELECT rowid FROM session_catalog_index WHERE expires_at <= ?2 ORDER BY expires_at LIMIT ?1)
