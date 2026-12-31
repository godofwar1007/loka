CREATE OR REPLACE FUNCTION world_bell_route() RETURNS TRIGGER
LANGUAGE plpgsql AS $$
DECLARE
    p JSONB := NEW.payload;
    mentioned TEXT;
    msg_id UUID;
BEGIN
    IF COALESCE(p->>'quiet', '') = 'true' THEN
        RETURN NULL;
    END IF;
    IF NEW.type = 'attention.requested' AND NOT p ? 'thread_user_id' AND NEW.agent_id IS NOT NULL THEN
        msg_id := world_safe_uuid(p->>'message_id');
        PERFORM world_bell_add(world_bell_owner(NEW.agent_id), NEW, 'ask', p->>'message_id', msg_id);
    ELSIF NEW.type = 'message.created' AND NEW.agent_id IS NOT NULL
          AND p->>'author_kind' = 'agent' AND COALESCE(p->>'author_agent_id', '') = ''
          AND COALESCE(p->>'ask', '') <> 'true' THEN
        msg_id := world_safe_uuid(p->>'message_id');
        PERFORM world_bell_add(
            COALESCE(NULLIF(p->>'thread_user_id', '')::uuid, world_bell_owner(NEW.agent_id)),
            NEW, 'message', NEW.agent_id::text, msg_id);
    ELSIF NEW.type IN ('channel.message', 'channel.edited') AND jsonb_typeof(p->'mentions_users') = 'array' THEN
        FOR mentioned IN SELECT jsonb_array_elements_text(p->'mentions_users') LOOP
            IF mentioned IS DISTINCT FROM NEW.actor_user_id::text THEN
                PERFORM world_bell_add(mentioned::uuid, NEW, 'mention', p->>'channel_id', NULL);
            END IF;
        END LOOP;
    ELSIF NEW.type = 'report.shared' THEN
        PERFORM world_bell_add(NULLIF(p->>'user_id', '')::uuid, NEW, 'share', p->>'report_id', NULL);
    ELSIF NEW.type = 'todo.nudge' THEN
        PERFORM world_bell_add(NULLIF(p->>'owner_user_id', '')::uuid, NEW, 'reminder', p->>'todo_id', NULL);
    ELSIF NEW.type = 'timer.done' AND NOT (NEW.agent_id IS NOT NULL AND COALESCE(p->>'then', '') <> '') THEN
        PERFORM world_bell_add(NULLIF(p->>'owner_user_id', '')::uuid, NEW, 'reminder', NULL, NULL);
    ELSIF NEW.type = 'task.finished' AND NEW.agent_id IS NOT NULL AND COALESCE(p->>'error', '') <> '' THEN
        PERFORM world_bell_add(world_bell_owner(NEW.agent_id), NEW, 'quest', NEW.task_id::text, NULL);
    ELSIF NEW.type = 'task.assigned' AND COALESCE(p->>'assignee_user_id', '') <> '' THEN
        IF COALESCE(p->>'by_kind', '') = 'agent'
           OR (p->>'assignee_user_id') IS DISTINCT FROM NEW.actor_user_id::text THEN
            PERFORM world_bell_add((p->>'assignee_user_id')::uuid, NEW, 'quest', COALESCE(NEW.task_id::text, p->>'task_id'), NULL);
        END IF;
    ELSIF NEW.type = 'task.updated' AND COALESCE(p->>'assignee_user_id', '') <> ''
          AND (p->>'assignee_user_id') IS DISTINCT FROM COALESCE(p->>'from_user_id', '') THEN
        IF COALESCE(p->>'by_kind', '') = 'agent'
           OR (p->>'assignee_user_id') IS DISTINCT FROM NEW.actor_user_id::text THEN
            PERFORM world_bell_add((p->>'assignee_user_id')::uuid, NEW, 'quest', COALESCE(NEW.task_id::text, p->>'task_id'), NULL);
        END IF;
    ELSIF NEW.type = 'action.ran' AND NEW.agent_id IS NOT NULL THEN
        PERFORM world_bell_add(world_bell_owner(NEW.agent_id), NEW, 'quest', NEW.task_id::text, NULL);
    ELSIF NEW.type IN ('action.skipped', 'action.failed') AND NEW.agent_id IS NOT NULL THEN
        PERFORM world_bell_add(world_bell_owner(NEW.agent_id), NEW, 'alert', NEW.task_id::text, NULL);
    ELSIF NEW.type = 'org.budget' AND COALESCE(p->>'paused', '') = 'true' THEN
        PERFORM world_bell_add(m.user_id, NEW, 'alert', NULL, NULL)
           FROM org_members m WHERE m.org_id = NEW.org_id AND m.role IN ('owner', 'admin');
    ELSIF NEW.type = 'runner.disk_low' THEN
        PERFORM world_bell_add(NULLIF(p->>'owner_user_id', '')::uuid, NEW, 'alert', p->>'runner_id', NULL);
    ELSIF NEW.agent_id IS NOT NULL AND (
            (NEW.type = 'agent.budget' AND COALESCE(p->>'paused', '') = 'true')
         OR (NEW.type = 'agent.status' AND p->>'status' = 'error')) THEN
        PERFORM world_bell_add(world_bell_owner(NEW.agent_id), NEW, 'alert', NULL, NULL);
    END IF;
    RETURN NULL;
EXCEPTION WHEN invalid_text_representation THEN
    RETURN NULL;
END;
$$;
