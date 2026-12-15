ALTER TABLE session_catalog_active ADD COLUMN activation_id BLOB NOT NULL
    DEFAULT x'00000000000000000000000000000000' CHECK (length(activation_id) = 16);
