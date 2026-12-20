SELECT a.generation, b.bundle_id, b.contract_id, b.defaults_ref,
       t.message_key, t.locale, t.variant, t.scope, t.scope_ref, t.body
FROM template_publication AS a
JOIN template_bundle AS b ON b.bundle_id = a.bundle_id
JOIN template_text AS t ON t.bundle_id = a.bundle_id
WHERE a.generation = COALESCE(?1, (SELECT generation FROM template_active))
AND EXISTS (
    SELECT 1 FROM sqlitedb_migrations
    WHERE version = 1 AND name = '0001_template_catalog.sql'
      AND sha256 = X'b14de4a707cbb6ddb926cbd4941c1e122031888ab87cde4b76d879eab8e9872b'
) AND EXISTS (
    SELECT 1 FROM sqlitedb_migrations
    WHERE version = 2 AND name = '0002_channel_scope.sql'
      AND sha256 = X'5dac110d37d905ce5f796a04656374b6cfbd926ea55a3ff6c0f5cccb67a27600'
) AND NOT EXISTS (
    SELECT 1 FROM sqlitedb_migrations WHERE version > 2
)
