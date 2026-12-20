UPDATE emoticon_command_replies SET state = ?2, data = iif(?2 = 'prepared', data, x'') WHERE canonical_message_id = ?1 AND state = 'prepared';
