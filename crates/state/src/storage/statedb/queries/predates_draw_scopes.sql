SELECT EXISTS (
    SELECT 1 FROM sqlite_master
    WHERE type = 'table' AND name IN ('draw_image_context', 'chatbot_draw_context_0004')
);
