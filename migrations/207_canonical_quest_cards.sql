CREATE INDEX IF NOT EXISTS idx_agent_messages_quest_card
    ON agent_messages (agent_id, (meta->>'task_id'), created_at DESC, id DESC)
    WHERE meta->>'kind' = 'quest' AND meta ? 'task_id';
