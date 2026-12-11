CREATE TABLE clickman_campaigns (
  id uuid PRIMARY KEY, project_id uuid NOT NULL REFERENCES clickman_projects(id) ON DELETE CASCADE,
  key text NOT NULL, name text NOT NULL, definition jsonb NOT NULL, maximum integer CHECK(maximum > 0),
  occupied integer NOT NULL DEFAULT 0, state text NOT NULL DEFAULT 'draft',
  activated_at timestamptz, closed_at timestamptz,
  created_at timestamptz NOT NULL, updated_at timestamptz NOT NULL,
  UNIQUE(project_id,key), UNIQUE(project_id,id), CHECK(maximum IS NULL OR occupied <= maximum)
);
CREATE INDEX clickman_campaign_entry ON clickman_campaigns(project_id,(definition->>'entry_trigger'));
CREATE INDEX clickman_campaign_steps_search ON clickman_campaigns USING gin ((definition->'steps') jsonb_path_ops);
CREATE TABLE clickman_message_templates (
  project_id uuid NOT NULL REFERENCES clickman_projects(id) ON DELETE CASCADE,
  key text NOT NULL, version integer NOT NULL, channel text NOT NULL, definition jsonb NOT NULL,
  created_at timestamptz NOT NULL, PRIMARY KEY(project_id,key,version)
);
CREATE TABLE clickman_campaign_members (
  project_id uuid NOT NULL, campaign_id uuid NOT NULL, recipient text NOT NULL, joined_at timestamptz NOT NULL,
  PRIMARY KEY(project_id,campaign_id,recipient),
  FOREIGN KEY(project_id,campaign_id) REFERENCES clickman_campaigns(project_id,id) ON DELETE CASCADE
);
CREATE INDEX clickman_members_by_account ON clickman_campaign_members(project_id,recipient);
CREATE TABLE clickman_campaign_action_runs (
  id uuid PRIMARY KEY, project_id uuid NOT NULL, campaign_id uuid NOT NULL, recipient text NOT NULL,
  step text NOT NULL, event_seq bigint NOT NULL, ordinal integer NOT NULL, action_key text NOT NULL, depends_on uuid REFERENCES clickman_campaign_action_runs(id) ON DELETE CASCADE,
  definition jsonb NOT NULL,
  due_at timestamptz NOT NULL, next_attempt_at timestamptz NOT NULL, lease uuid, lease_until timestamptz,
  attempts integer NOT NULL DEFAULT 0, status text NOT NULL DEFAULT 'pending', reason text, result jsonb, created_at timestamptz NOT NULL,
  UNIQUE(project_id,campaign_id,recipient,step,event_seq,action_key), UNIQUE(project_id,campaign_id,recipient,step,ordinal,action_key), UNIQUE(project_id,id),
  FOREIGN KEY(project_id,campaign_id,recipient) REFERENCES clickman_campaign_members ON DELETE CASCADE
);
CREATE INDEX clickman_campaign_due ON clickman_campaign_action_runs(project_id,next_attempt_at,id) WHERE status IN ('pending','running','sending');
CREATE INDEX clickman_action_dependency ON clickman_campaign_action_runs(depends_on) WHERE depends_on IS NOT NULL;
CREATE TABLE clickman_message_deliveries (
  id uuid PRIMARY KEY, sequence bigint GENERATED ALWAYS AS IDENTITY, action_run_id uuid, project_id uuid NOT NULL REFERENCES clickman_projects ON DELETE CASCADE, recipient text NOT NULL,
  template_key text, template_version integer, type text NOT NULL, data jsonb NOT NULL,
  created_at timestamptz NOT NULL, shown_at timestamptz, receipts jsonb NOT NULL DEFAULT '{}',
  provider_id text, UNIQUE(project_id,action_run_id,type), UNIQUE(project_id,provider_id),
  CHECK ((action_run_id IS NOT NULL AND template_key IS NOT NULL AND template_version IS NOT NULL)
      OR (action_run_id IS NULL AND template_key IS NULL AND template_version IS NULL AND type='in_app')),
  FOREIGN KEY(project_id,action_run_id) REFERENCES clickman_campaign_action_runs(project_id,id) ON DELETE CASCADE,
  FOREIGN KEY(project_id,template_key,template_version) REFERENCES clickman_message_templates(project_id,key,version)
);
CREATE INDEX clickman_unshown ON clickman_message_deliveries(project_id,recipient,created_at,sequence) WHERE type='in_app' AND shown_at IS NULL;
CREATE FUNCTION clickman_notify_release() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.type='in_app' THEN
    PERFORM pg_notify('clickman_release',json_build_array(NEW.project_id,NEW.recipient)::text);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER notify_release AFTER INSERT ON clickman_message_deliveries FOR EACH ROW EXECUTE FUNCTION clickman_notify_release();


-- Public write keys and authenticated producers own separate receipt namespaces.
ALTER TABLE clickman_deliveries DROP CONSTRAINT clickman_deliveries_project_id_message_id_fkey;
ALTER TABLE clickman_events DROP CONSTRAINT clickman_events_pkey,
  ADD COLUMN origin text NOT NULL DEFAULT 'event',
  ADD COLUMN campaign_seq bigint,
  ADD COLUMN campaign_pending boolean NOT NULL DEFAULT false,
  ALTER COLUMN properties DROP NOT NULL,
  ADD CONSTRAINT clickman_event_payload CHECK (properties IS NOT NULL OR
      (origin='event' AND rotated_at IS NOT NULL AND campaign_seq IS NOT NULL)),
  ADD PRIMARY KEY(project_id,origin,message_id);
DROP INDEX clickman_events_rotation,clickman_events_expiry;
CREATE INDEX clickman_events_rotation ON clickman_events(project_id,received_at,message_id) WHERE origin='event' AND rotated_at IS NULL;
CREATE INDEX clickman_events_expiry ON clickman_events(project_id,received_at) WHERE origin='event' AND rotated_at IS NOT NULL AND properties IS NOT NULL;
ALTER TABLE clickman_deliveries ADD COLUMN event_origin text GENERATED ALWAYS AS ('event'::text) STORED,
  ADD FOREIGN KEY(project_id,event_origin,message_id) REFERENCES clickman_events(project_id,origin,message_id) ON DELETE CASCADE;
CREATE SEQUENCE clickman_event_order;
CREATE UNIQUE INDEX clickman_campaign_sequence ON clickman_events(campaign_seq) WHERE campaign_seq IS NOT NULL;
CREATE INDEX clickman_campaign_event_queue ON clickman_events(project_id,campaign_seq) WHERE campaign_pending;
CREATE INDEX clickman_account_event_history ON clickman_events(project_id,external_id,(origin||':'||event),occurred_at,campaign_seq);
CREATE FUNCTION clickman_campaign_uses(config jsonb, trigger_key text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
 SELECT config->>'entry_trigger'=trigger_key OR config->'steps' @> jsonb_build_array(jsonb_build_object('trigger',trigger_key))
$$;
CREATE FUNCTION clickman_enqueue_events() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE p uuid;
BEGIN
 FOR p IN SELECT DISTINCT n.project_id FROM accepted n
  WHERE n.external_id<>'*' AND EXISTS (SELECT FROM clickman_campaigns c WHERE c.project_id=n.project_id
    AND clickman_campaign_uses(c.definition,n.origin||':'||n.event)) ORDER BY n.project_id
 LOOP
  PERFORM pg_advisory_xact_lock(hashtextextended(p::text,731));
  WITH matched AS MATERIALIZED (
    SELECT n.origin,n.message_id FROM accepted n WHERE n.project_id=p AND n.external_id<>'*'
      AND EXISTS (SELECT FROM clickman_campaigns c WHERE c.project_id=p AND clickman_campaign_uses(c.definition,n.origin||':'||n.event))
    ORDER BY n.occurred_at,n.message_id
  ), numbered AS MATERIALIZED (SELECT m.*,nextval('clickman_event_order') AS seq FROM matched m)
  UPDATE clickman_events e SET campaign_seq=m.seq,campaign_pending=true FROM numbered m
    WHERE e.project_id=p AND e.origin=m.origin AND e.message_id=m.message_id;
 END LOOP;
 RETURN NULL;
END $$;
CREATE TRIGGER campaign_enqueue AFTER INSERT ON clickman_events REFERENCING NEW TABLE AS accepted
FOR EACH STATEMENT EXECUTE FUNCTION clickman_enqueue_events();
CREATE FUNCTION clickman_campaign_segment_entry() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF EXISTS (SELECT FROM clickman_campaigns WHERE project_id=NEW.project_id AND clickman_campaign_uses(definition,'segment:'||NEW.segment_id)) THEN
   INSERT INTO clickman_events(project_id,origin,message_id,external_id,event,occurred_at,source,properties,context)
   VALUES(NEW.project_id,'segment',NEW.id,NEW.payload->>'externalId',NEW.segment_id::text,NEW.created_at,'segment',NEW.payload,'{}')
   ON CONFLICT DO NOTHING;
 END IF;
 RETURN NULL;
END $$;
CREATE TRIGGER campaign_segment_entry AFTER INSERT ON clickman_segment_entries
FOR EACH ROW EXECUTE FUNCTION clickman_campaign_segment_entry();
