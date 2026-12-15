SELECT (SELECT count(*) FROM sqlitedb_migrations),
       (SELECT count(*) FROM iris_webhook_inbox WHERE scope = 'chatbotrs'),
       EXISTS (
           SELECT 1 FROM iris_webhook_inbox
           WHERE scope = 'chatbotrs' AND status IN ('pending', 'processing')
       ),
       (SELECT count(*) = 1 AND min(integrity_check) = 'ok' FROM pragma_integrity_check)
           AND NOT EXISTS (SELECT 1 FROM pragma_foreign_key_check)
