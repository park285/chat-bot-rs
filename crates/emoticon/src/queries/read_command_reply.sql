SELECT room_id, user_id, client_request_id, content_type, data, content_sha256, state FROM emoticon_command_replies WHERE canonical_message_id = ?1;
