ALTER TABLE world_runners
  ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE,
  ADD COLUMN IF NOT EXISTS bridge_runner_id UUID REFERENCES world_runners(id) ON DELETE SET NULL,
  ADD COLUMN IF NOT EXISTS remote_url TEXT,
  ADD COLUMN IF NOT EXISTS remote_environment_id TEXT;

ALTER TABLE world_runners DROP CONSTRAINT IF EXISTS world_runners_t3code_no_share;
ALTER TABLE world_runners ADD CONSTRAINT world_runners_t3code_no_share
  CHECK (platform <> 't3code' OR (NOT shared AND shared_by IS NULL AND shared_org_id IS NULL));

ALTER TABLE world_runners DROP CONSTRAINT IF EXISTS world_runners_t3code_org_required;
ALTER TABLE world_runners ADD CONSTRAINT world_runners_t3code_org_required
  CHECK (platform <> 't3code' OR org_id IS NOT NULL);

ALTER TABLE world_runners DROP CONSTRAINT IF EXISTS world_runners_bridge_not_self;
ALTER TABLE world_runners ADD CONSTRAINT world_runners_bridge_not_self
  CHECK (bridge_runner_id IS NULL OR bridge_runner_id <> id);

CREATE INDEX IF NOT EXISTS idx_world_runners_owner_org
  ON world_runners (owner_user_id, org_id) WHERE status <> 'revoked';

CREATE INDEX IF NOT EXISTS idx_world_runners_bridge
  ON world_runners (bridge_runner_id) WHERE bridge_runner_id IS NOT NULL AND status <> 'revoked';

CREATE OR REPLACE FUNCTION world_runner_bridge_owner() RETURNS trigger AS $$
BEGIN
  IF NEW.bridge_runner_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM world_runners b
    WHERE b.id = NEW.bridge_runner_id
      AND b.owner_user_id = NEW.owner_user_id
      AND b.platform <> 't3code'
  ) THEN
    RAISE EXCEPTION 'bridge runner must belong to the same owner and cannot be a t3code device' USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS world_runners_bridge_owner ON world_runners;
CREATE TRIGGER world_runners_bridge_owner BEFORE INSERT OR UPDATE OF bridge_runner_id, owner_user_id ON world_runners
  FOR EACH ROW EXECUTE FUNCTION world_runner_bridge_owner();

CREATE OR REPLACE FUNCTION world_agent_runner_org_scope() RETURNS trigger AS $$
DECLARE
  runner_org UUID;
BEGIN
  IF NEW.runner_id IS NOT NULL THEN
    SELECT org_id INTO runner_org FROM world_runners WHERE id = NEW.runner_id;
    IF runner_org IS NOT NULL AND runner_org IS DISTINCT FROM NEW.org_id THEN
      RAISE EXCEPTION 'agent cannot use a device from another organization' USING ERRCODE = 'check_violation';
    END IF;
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS agent_profiles_runner_org_scope ON agent_profiles;
CREATE TRIGGER agent_profiles_runner_org_scope BEFORE INSERT OR UPDATE OF runner_id, org_id ON agent_profiles
  FOR EACH ROW EXECUTE FUNCTION world_agent_runner_org_scope();

CREATE OR REPLACE FUNCTION world_session_runner_affinity() RETURNS trigger AS $$
DECLARE
  parent_runner UUID;
  agent_runner UUID;
  agent_owner UUID;
  agent_org UUID;
BEGIN
  SELECT runner_id, owner_user_id, org_id INTO agent_runner, agent_owner, agent_org
    FROM agent_profiles WHERE id = NEW.agent_id FOR SHARE;
  IF NEW.role = 'direct' AND NEW.runner_id IS NOT NULL THEN
    IF NOT EXISTS (
      SELECT 1 FROM world_runners
      WHERE id = NEW.runner_id
        AND owner_user_id IS NOT DISTINCT FROM agent_owner
        AND (org_id IS NULL OR org_id = agent_org)
    ) THEN
      RAISE EXCEPTION 'folder sessions run only on a device of the agent owner in the same organization';
    END IF;
    RETURN NEW;
  END IF;
  IF NEW.parent_session_id IS NOT NULL THEN
    SELECT runner_id INTO parent_runner FROM agent_sessions WHERE id = NEW.parent_session_id FOR SHARE;
  END IF;
  IF parent_runner IS NOT NULL AND agent_runner IS DISTINCT FROM parent_runner THEN
    RAISE EXCEPTION 'agent runner differs from parent session runner';
  END IF;
  NEW.runner_id := COALESCE(parent_runner, agent_runner);
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;
