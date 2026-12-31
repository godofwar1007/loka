CREATE TABLE IF NOT EXISTS user_org_integrations (
  user_id               UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  org_id                UUID NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
  slack_source          TEXT NOT NULL DEFAULT 'both' CHECK (slack_source IN ('desktop', 'app', 'both')),
  github_feed           BOOLEAN NOT NULL DEFAULT FALSE,
  github_feed_primed_at TIMESTAMPTZ,
  github_feed_seen_at   TIMESTAMPTZ,
  academy_on            BOOLEAN NOT NULL DEFAULT FALSE,
  updated_at            TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  PRIMARY KEY (user_id, org_id)
);

CREATE INDEX IF NOT EXISTS user_org_integrations_github_on
  ON user_org_integrations (user_id, org_id) WHERE github_feed;

INSERT INTO user_org_integrations (
  user_id, org_id, slack_source, github_feed, github_feed_primed_at, github_feed_seen_at, academy_on
)
SELECT
  u.id,
  COALESCE(
    world_active_org(u.id),
    (SELECT m.org_id FROM org_members m WHERE m.user_id = u.id ORDER BY m.joined_at ASC LIMIT 1),
    world_default_org()
  ),
  u.slack_source,
  u.github_feed,
  u.github_feed_primed_at,
  u.github_feed_seen_at,
  u.academy_on
FROM users u
WHERE u.slack_source <> 'both'
   OR u.github_feed
   OR u.github_feed_primed_at IS NOT NULL
   OR u.github_feed_seen_at IS NOT NULL
   OR u.academy_on
ON CONFLICT (user_id, org_id) DO NOTHING;

ALTER TABLE slack_identities ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE slack_identities s
SET org_id = COALESCE(
  world_active_org(s.user_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = s.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE s.user_id IS NOT NULL AND s.org_id IS NULL;

CREATE INDEX IF NOT EXISTS slack_identities_user_org
  ON slack_identities (user_id, org_id) WHERE user_id IS NOT NULL;

ALTER TABLE slack_link_codes ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE slack_link_codes c
SET org_id = COALESCE(
  world_active_org(c.user_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = c.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE c.org_id IS NULL;

ALTER TABLE slack_link_codes ALTER COLUMN org_id SET NOT NULL;

ALTER TABLE slack_bot_threads ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE slack_bot_threads t
SET org_id = COALESCE(
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = t.agent_id),
  world_active_org(t.owner_user_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = t.owner_user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE t.org_id IS NULL;

ALTER TABLE slack_bot_threads ALTER COLUMN org_id SET NOT NULL;

CREATE INDEX IF NOT EXISTS slack_bot_threads_org ON slack_bot_threads (org_id, created_at);

CREATE OR REPLACE FUNCTION world_fill_slack_bot_thread_org() RETURNS trigger AS $$
BEGIN
  IF NEW.org_id IS NULL THEN
    SELECT a.org_id INTO NEW.org_id FROM agent_profiles a WHERE a.id = NEW.agent_id;
  END IF;
  IF NEW.org_id IS NULL THEN
    NEW.org_id := COALESCE(world_active_org(NEW.owner_user_id), world_default_org());
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS world_slack_bot_threads_org ON slack_bot_threads;
CREATE TRIGGER world_slack_bot_threads_org BEFORE INSERT ON slack_bot_threads
  FOR EACH ROW EXECUTE FUNCTION world_fill_slack_bot_thread_org();

ALTER TABLE github_seen ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE github_seen g
SET org_id = COALESCE(
  world_active_org(g.user_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = g.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE g.org_id IS NULL;

ALTER TABLE github_seen ALTER COLUMN org_id SET NOT NULL;
ALTER TABLE github_seen DROP CONSTRAINT IF EXISTS github_seen_pkey;
ALTER TABLE github_seen ADD PRIMARY KEY (user_id, org_id, notification_id, updated_at);
DROP INDEX IF EXISTS github_seen_created_at;
CREATE INDEX IF NOT EXISTS github_seen_created_at ON github_seen (user_id, org_id, created_at);

ALTER TABLE user_progress ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE user_progress p
SET org_id = COALESCE(
  world_active_org(p.user_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = p.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE p.org_id IS NULL;

ALTER TABLE user_progress ALTER COLUMN org_id SET DEFAULT world_default_org();
ALTER TABLE user_progress ALTER COLUMN org_id SET NOT NULL;
ALTER TABLE user_progress DROP CONSTRAINT IF EXISTS user_progress_pkey;
ALTER TABLE user_progress ADD PRIMARY KEY (user_id, org_id);

ALTER TABLE challenge_attempts ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE challenge_attempts a
SET org_id = COALESCE(
  (SELECT i.org_id FROM world_items i WHERE i.id = a.challenge_id),
  world_active_org(a.user_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = a.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE a.org_id IS NULL;

ALTER TABLE challenge_attempts ALTER COLUMN org_id SET NOT NULL;

CREATE INDEX IF NOT EXISTS idx_challenge_attempts_user_org
  ON challenge_attempts (user_id, org_id, created_at DESC);

CREATE OR REPLACE FUNCTION world_fill_challenge_attempt_org() RETURNS trigger AS $$
BEGIN
  IF NEW.org_id IS NULL THEN
    SELECT i.org_id INTO NEW.org_id FROM world_items i WHERE i.id = NEW.challenge_id;
  END IF;
  IF NEW.org_id IS NULL THEN
    NEW.org_id := COALESCE(world_active_org(NEW.user_id), world_default_org());
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS world_challenge_attempts_org ON challenge_attempts;
CREATE TRIGGER world_challenge_attempts_org BEFORE INSERT ON challenge_attempts
  FOR EACH ROW EXECUTE FUNCTION world_fill_challenge_attempt_org();

ALTER TABLE academy_offers ADD COLUMN IF NOT EXISTS org_id UUID REFERENCES orgs(id) ON DELETE CASCADE;

UPDATE academy_offers o
SET org_id = COALESCE(
  (SELECT a.org_id FROM agent_profiles a WHERE a.id = o.agent_id),
  (SELECT t.org_id FROM agent_tasks t WHERE t.id = o.task_id),
  (SELECT i.org_id FROM world_items i WHERE i.id = o.challenge_id),
  world_active_org(o.user_id),
  (SELECT m.org_id FROM org_members m WHERE m.user_id = o.user_id ORDER BY m.joined_at ASC LIMIT 1),
  world_default_org()
)
WHERE o.org_id IS NULL;

ALTER TABLE academy_offers ALTER COLUMN org_id SET NOT NULL;

DROP INDEX IF EXISTS idx_academy_offers_one_open;
CREATE UNIQUE INDEX IF NOT EXISTS idx_academy_offers_one_open
  ON academy_offers (user_id, org_id) WHERE status = 'open';
CREATE INDEX IF NOT EXISTS idx_academy_offers_user_org
  ON academy_offers (user_id, org_id, created_at DESC);

CREATE OR REPLACE FUNCTION world_fill_academy_offer_org() RETURNS trigger AS $$
BEGIN
  IF NEW.org_id IS NULL AND NEW.agent_id IS NOT NULL THEN
    SELECT a.org_id INTO NEW.org_id FROM agent_profiles a WHERE a.id = NEW.agent_id;
  END IF;
  IF NEW.org_id IS NULL AND NEW.task_id IS NOT NULL THEN
    SELECT t.org_id INTO NEW.org_id FROM agent_tasks t WHERE t.id = NEW.task_id;
  END IF;
  IF NEW.org_id IS NULL AND NEW.challenge_id IS NOT NULL THEN
    SELECT i.org_id INTO NEW.org_id FROM world_items i WHERE i.id = NEW.challenge_id;
  END IF;
  IF NEW.org_id IS NULL THEN
    NEW.org_id := COALESCE(world_active_org(NEW.user_id), world_default_org());
  END IF;
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS world_academy_offers_org ON academy_offers;
CREATE TRIGGER world_academy_offers_org BEFORE INSERT ON academy_offers
  FOR EACH ROW EXECUTE FUNCTION world_fill_academy_offer_org();
