UPDATE world_todos t
SET org_id = COALESCE(
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = t.added_by_agent),
  world_active_org(t.owner_user_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = t.owner_user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE t.org_id IS NULL;

ALTER TABLE world_todos ALTER COLUMN org_id SET NOT NULL;

CREATE INDEX IF NOT EXISTS world_todos_owner_org_status_idx
  ON world_todos (owner_user_id, org_id, status);

CREATE OR REPLACE FUNCTION world_fill_event_org() RETURNS trigger AS $$
BEGIN
  IF NEW.org_id IS NULL AND NEW.agent_id IS NOT NULL THEN
    SELECT org_id INTO NEW.org_id FROM agent_profiles WHERE id = NEW.agent_id;
  END IF;
  IF NEW.org_id IS NULL AND NEW.task_id IS NOT NULL THEN
    SELECT org_id INTO NEW.org_id FROM agent_tasks WHERE id = NEW.task_id;
  END IF;
  IF NEW.org_id IS NULL AND NEW.session_id IS NOT NULL THEN
    SELECT a.org_id INTO NEW.org_id FROM agent_sessions s JOIN agent_profiles a ON a.id = s.agent_id WHERE s.id = NEW.session_id;
  END IF;
  IF NEW.org_id IS NULL AND NEW.run_id IS NOT NULL THEN
    SELECT a.org_id INTO NEW.org_id FROM session_runs r JOIN agent_profiles a ON a.id = r.agent_id WHERE r.id = NEW.run_id;
  END IF;
  IF NEW.org_id IS NULL AND NEW.payload ? 'channel_id' THEN
    SELECT org_id INTO NEW.org_id FROM channels WHERE id = world_safe_uuid(NEW.payload->>'channel_id');
  END IF;
  IF NEW.org_id IS NULL AND NEW.payload ? 'report_id' THEN
    SELECT org_id INTO NEW.org_id FROM world_reports WHERE id = world_safe_uuid(NEW.payload->>'report_id');
  END IF;
  IF NEW.org_id IS NULL AND NEW.payload ? 'region_id' THEN
    SELECT org_id INTO NEW.org_id FROM world_regions WHERE id = world_safe_uuid(NEW.payload->>'region_id');
  END IF;
  IF NEW.org_id IS NULL AND NEW.payload ? 'item_id' THEN
    SELECT org_id INTO NEW.org_id FROM world_items WHERE id = world_safe_uuid(NEW.payload->>'item_id');
  END IF;
  IF NEW.org_id IS NULL AND NEW.payload ? 'todo_id' THEN
    SELECT org_id INTO NEW.org_id FROM world_todos WHERE id = world_safe_uuid(NEW.payload->>'todo_id');
  END IF;
  IF NEW.org_id IS NULL AND NEW.payload ? 'org_id' THEN
    SELECT id INTO NEW.org_id FROM orgs WHERE id = world_safe_uuid(NEW.payload->>'org_id');
  END IF;
  IF NEW.org_id IS NULL THEN
    NEW.org_id := COALESCE(
      world_active_org(NEW.actor_user_id),
      world_active_org(world_safe_uuid(NEW.payload->>'owner_user_id')),
      world_only_org());
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

ALTER TABLE world_command_rules
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE world_command_rules r
SET org_id = COALESCE(
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = r.agent_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = r.owner_user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE r.org_id IS NULL;

ALTER TABLE world_command_rules ALTER COLUMN org_id SET NOT NULL;

DROP INDEX IF EXISTS idx_world_command_rules_unique;
CREATE UNIQUE INDEX IF NOT EXISTS idx_world_command_rules_unique
  ON world_command_rules (owner_user_id, org_id, COALESCE(agent_id, '00000000-0000-0000-0000-000000000000'::uuid), kind, rule);
CREATE INDEX IF NOT EXISTS idx_world_command_rules_owner_org
  ON world_command_rules (owner_user_id, org_id);

CREATE OR REPLACE FUNCTION world_command_rule_owner() RETURNS TRIGGER AS $$
BEGIN
  IF NEW.agent_id IS NOT NULL
     AND NOT EXISTS (
       SELECT 1 FROM agent_profiles a
       WHERE a.id = NEW.agent_id AND a.owner_user_id = NEW.owner_user_id AND a.org_id = NEW.org_id
     ) THEN
    RAISE EXCEPTION 'command rules need an agent of the same owner and organization' USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

ALTER TABLE world_environment
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;
ALTER TABLE world_environment_agents
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;
ALTER TABLE world_environment_variants
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;
ALTER TABLE world_environment_choices
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE world_environment e
SET org_id = COALESCE(
  (SELECT m.org_id FROM org_members m WHERE m.user_id = e.owner_user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE e.org_id IS NULL;

UPDATE world_environment_agents g
SET org_id = COALESCE(
  (SELECT e.org_id FROM world_environment e WHERE e.owner_user_id = g.owner_user_id AND e.name = g.name LIMIT 1),
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = g.agent_id),
  world_default_org()
)
WHERE g.org_id IS NULL;

DELETE FROM world_environment_agents g
WHERE NOT EXISTS (
  SELECT 1 FROM agent_profiles a WHERE a.id = g.agent_id AND a.org_id = g.org_id
);

UPDATE world_environment_variants v
SET org_id = COALESCE(
  (SELECT e.org_id FROM world_environment e WHERE e.owner_user_id = v.owner_user_id AND e.name = v.name LIMIT 1),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = v.owner_user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE v.org_id IS NULL;

UPDATE world_environment_choices c
SET org_id = COALESCE(
  (SELECT v.org_id FROM world_environment_variants v WHERE v.owner_user_id = c.owner_user_id AND v.name = c.name AND v.environment = c.environment LIMIT 1),
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = c.agent_id),
  world_default_org()
)
WHERE c.org_id IS NULL;

DELETE FROM world_environment_choices c
WHERE NOT EXISTS (
  SELECT 1 FROM agent_profiles a WHERE a.id = c.agent_id AND a.org_id = c.org_id
);

ALTER TABLE world_environment ALTER COLUMN org_id SET NOT NULL;
ALTER TABLE world_environment_agents ALTER COLUMN org_id SET NOT NULL;
ALTER TABLE world_environment_variants ALTER COLUMN org_id SET NOT NULL;
ALTER TABLE world_environment_choices ALTER COLUMN org_id SET NOT NULL;

DO $$
DECLARE
  con RECORD;
BEGIN
  FOR con IN
    SELECT conrelid::regclass AS tbl, conname
    FROM pg_constraint
    WHERE contype = 'f'
      AND conrelid IN (
        'world_environment_agents'::regclass,
        'world_environment_variants'::regclass,
        'world_environment_choices'::regclass
      )
      AND confrelid IN (
        'world_environment'::regclass,
        'world_environment_variants'::regclass
      )
  LOOP
    EXECUTE format('ALTER TABLE %s DROP CONSTRAINT IF EXISTS %I', con.tbl, con.conname);
  END LOOP;
END $$;

ALTER TABLE world_environment DROP CONSTRAINT IF EXISTS world_environment_pkey;
ALTER TABLE world_environment ADD PRIMARY KEY (owner_user_id, org_id, name);

ALTER TABLE world_environment_agents DROP CONSTRAINT IF EXISTS world_environment_agents_pkey;
ALTER TABLE world_environment_agents ADD PRIMARY KEY (owner_user_id, org_id, name, agent_id);
ALTER TABLE world_environment_agents
  ADD CONSTRAINT world_environment_agents_env_fkey
  FOREIGN KEY (owner_user_id, org_id, name)
  REFERENCES world_environment(owner_user_id, org_id, name) ON DELETE CASCADE;

ALTER TABLE world_environment_variants DROP CONSTRAINT IF EXISTS world_environment_variants_pkey;
ALTER TABLE world_environment_variants ADD PRIMARY KEY (owner_user_id, org_id, name, environment);
ALTER TABLE world_environment_variants
  ADD CONSTRAINT world_environment_variants_env_fkey
  FOREIGN KEY (owner_user_id, org_id, name)
  REFERENCES world_environment(owner_user_id, org_id, name) ON DELETE CASCADE;

ALTER TABLE world_environment_choices DROP CONSTRAINT IF EXISTS world_environment_choices_pkey;
ALTER TABLE world_environment_choices ADD PRIMARY KEY (agent_id, org_id, name);
ALTER TABLE world_environment_choices
  ADD CONSTRAINT world_environment_choices_variant_fkey
  FOREIGN KEY (owner_user_id, org_id, name, environment)
  REFERENCES world_environment_variants(owner_user_id, org_id, name, environment) ON DELETE CASCADE;

DROP INDEX IF EXISTS idx_world_environment_choices_owner;
CREATE INDEX IF NOT EXISTS idx_world_environment_choices_owner_org
  ON world_environment_choices (owner_user_id, org_id);

CREATE OR REPLACE FUNCTION world_environment_choice_owner() RETURNS TRIGGER AS $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM agent_profiles a
    WHERE a.id = NEW.agent_id AND a.owner_user_id = NEW.owner_user_id AND a.org_id = NEW.org_id
  ) THEN
    RAISE EXCEPTION 'key environment choices need an agent of the same owner and organization' USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

UPDATE world_rules r
SET org_id = COALESCE(
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = ANY(r.agent_ids) LIMIT 1),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = r.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE r.org_id IS NULL;

ALTER TABLE world_rules ALTER COLUMN org_id SET NOT NULL;

DROP INDEX IF EXISTS idx_world_rules_default_key;
CREATE UNIQUE INDEX IF NOT EXISTS idx_world_rules_default_key
  ON world_rules (user_id, org_id, default_key) WHERE default_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_world_rules_org_user
  ON world_rules (org_id, user_id);

CREATE OR REPLACE FUNCTION world_fill_rule_org() RETURNS trigger AS $$
BEGIN
  IF NEW.org_id IS NULL THEN
    NEW.org_id := COALESCE(
      world_active_org(NEW.user_id),
      (SELECT m.org_id FROM org_members m WHERE m.user_id = NEW.user_id ORDER BY m.joined_at ASC LIMIT 1),
      world_only_org(),
      world_default_org()
    );
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

UPDATE world_host_grants g
SET org_id = COALESCE(
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = ANY(g.agent_ids) LIMIT 1),
  (SELECT t.org_id FROM agent_tasks t WHERE t.id = g.task_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = g.owner_user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE g.org_id IS NULL;

ALTER TABLE world_host_grants ALTER COLUMN org_id SET NOT NULL;

CREATE INDEX IF NOT EXISTS idx_world_host_grants_owner_org
  ON world_host_grants (owner_user_id, org_id, created_at);

ALTER TABLE world_practice_coach_prefs
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE world_practice_coach_prefs p
SET org_id = COALESCE(
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = p.agent_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = p.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE p.org_id IS NULL;

ALTER TABLE world_practice_coach_prefs ALTER COLUMN org_id SET NOT NULL;

ALTER TABLE world_practice_coach_prefs DROP CONSTRAINT IF EXISTS world_practice_coach_prefs_pkey;
ALTER TABLE world_practice_coach_prefs ADD PRIMARY KEY (user_id, org_id, subject);

ALTER TABLE world_trusted
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE world_trusted t
SET org_id = COALESCE(
  (SELECT m.org_id FROM org_members m
   JOIN org_members m2 ON m2.org_id = m.org_id AND m2.user_id = t.user_id
   WHERE m.user_id = t.owner_user_id
   ORDER BY m.joined_at ASC LIMIT 1),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = t.owner_user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE t.org_id IS NULL;

ALTER TABLE world_trusted ALTER COLUMN org_id SET NOT NULL;

ALTER TABLE world_trusted DROP CONSTRAINT IF EXISTS world_trusted_pkey;
ALTER TABLE world_trusted ADD PRIMARY KEY (owner_user_id, org_id, user_id);

CREATE OR REPLACE FUNCTION world_inbox_guest() RETURNS trigger AS $$
DECLARE
  owner UUID;
  agent_org UUID;
  sender UUID;
  author_agent UUID;
  is_owner BOOLEAN;
  is_trusted BOOLEAN;
BEGIN
  SELECT owner_user_id, org_id INTO owner, agent_org FROM agent_profiles WHERE id = NEW.agent_id;
  IF NEW.event_seq IS NOT NULL THEN
    SELECT actor_user_id INTO sender FROM world_events WHERE seq = NEW.event_seq;
  END IF;
  IF sender IS NULL AND jsonb_typeof(NEW.payload) = 'object'
     AND NEW.payload->>'author_agent_id' ~ '^[0-9a-fA-F-]{36}$' THEN
    author_agent := (NEW.payload->>'author_agent_id')::uuid;
    SELECT owner_user_id INTO sender FROM agent_profiles WHERE id = author_agent;
  END IF;
  is_owner := sender IS NOT NULL AND owner IS NOT NULL AND sender = owner;
  is_trusted := sender IS NOT NULL AND owner IS NOT NULL AND NOT is_owner
    AND EXISTS (SELECT 1 FROM world_trusted t WHERE t.owner_user_id = owner AND t.org_id = agent_org AND t.user_id = sender);
  NEW.guest := sender IS NOT NULL AND owner IS NOT NULL AND NOT is_owner AND NOT is_trusted;
  IF jsonb_typeof(NEW.payload) = 'object' THEN
    NEW.payload := (NEW.payload - 'from_owner' - 'trusted')
      || jsonb_build_object(
           'from_owner', is_owner AND author_agent IS NULL,
           'trusted', is_trusted);
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

ALTER TABLE repo_profiles
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE repo_profiles r
SET org_id = COALESCE(
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = r.review_agent_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = r.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE r.org_id IS NULL;

ALTER TABLE repo_profiles ALTER COLUMN org_id SET NOT NULL;

ALTER TABLE repo_profiles DROP CONSTRAINT IF EXISTS repo_profiles_repo_key;
CREATE UNIQUE INDEX IF NOT EXISTS repo_profiles_user_org_repo_key
  ON repo_profiles (user_id, org_id, repo);
CREATE INDEX IF NOT EXISTS idx_repo_profiles_org
  ON repo_profiles (org_id);

ALTER TABLE world_mcp_servers
  DROP CONSTRAINT IF EXISTS world_mcp_servers_name_key;
CREATE UNIQUE INDEX IF NOT EXISTS world_mcp_servers_org_name_key
  ON world_mcp_servers (org_id, name);

CREATE OR REPLACE FUNCTION world_sync_member_role() RETURNS trigger AS $$
DECLARE
  person UUID := COALESCE(NEW.user_id, OLD.user_id);
BEGIN
  UPDATE users SET
    world_role = (
      SELECT world_ladder_role(m.role) FROM org_members m
      JOIN orgs o ON o.id = m.org_id AND o.suspended_at IS NULL
      WHERE m.user_id = person
      ORDER BY CASE m.role WHEN 'owner' THEN 0 WHEN 'admin' THEN 0 WHEN 'member' THEN 1 ELSE 2 END
      LIMIT 1
    ),
    main_agent_id = CASE
      WHEN main_agent_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM agent_profiles WHERE id = users.main_agent_id) THEN NULL
      ELSE main_agent_id
    END
  WHERE id = person;
  RETURN NULL;
END;
$$ LANGUAGE plpgsql;
