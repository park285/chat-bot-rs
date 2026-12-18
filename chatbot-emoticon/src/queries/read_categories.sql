SELECT position, name, aliases_json
FROM emoticon_categories
WHERE pack_name = ?1
ORDER BY position;
