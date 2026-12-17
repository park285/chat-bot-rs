SELECT canonical_message_id, CASE
           WHEN state = 'sending' AND EXISTS (
               SELECT 1 FROM chatbot_unrecorded_summary_rejections WHERE canonical_message_id = ?1
           ) THEN 'repair_rejection'
           ELSE state
       END,
       room_id = ?2 AND user_id = ?3 AND thread_id = ?4 AND client_request_id = ?5 AS matching
FROM chat_summary_deliveries WHERE canonical_message_id = ?1
UNION ALL
SELECT canonical_message_id, state, 1
FROM chat_summary_deliveries
WHERE room_id = ?2 AND user_id = ?3 AND thread_id = ?4
  AND state = 'confirmed' AND canonical_message_id <> ?1

UNION ALL
SELECT canonical_message_id, 'repair_rejection', 1
FROM chatbot_unrecorded_summary_rejections
WHERE room_id = ?2 AND user_id = ?3 AND thread_id = ?4 AND canonical_message_id <> ?1
