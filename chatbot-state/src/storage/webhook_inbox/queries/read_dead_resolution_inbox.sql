SELECT * FROM iris_webhook_inbox
WHERE id IN (SELECT value FROM json_each(?1))
ORDER BY id
