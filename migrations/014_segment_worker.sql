ALTER TABLE clickman_projects ADD COLUMN report_revision bigint NOT NULL DEFAULT 0;
CREATE FUNCTION clickman_invalidate_report() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE clickman_projects SET report_revision=report_revision+1 WHERE id=COALESCE(NEW.project_id,OLD.project_id);
  RETURN NULL;
END $$;
CREATE TRIGGER report_funnel_changed AFTER INSERT OR UPDATE OR DELETE ON clickman_funnels
FOR EACH ROW EXECUTE FUNCTION clickman_invalidate_report();
CREATE TRIGGER report_identity_changed AFTER UPDATE OF merged_into_id,erased_at ON clickman_actors
FOR EACH ROW WHEN (OLD.merged_into_id IS DISTINCT FROM NEW.merged_into_id OR OLD.erased_at IS DISTINCT FROM NEW.erased_at)
EXECUTE FUNCTION clickman_invalidate_report();

ALTER TABLE clickman_segments ADD COLUMN ready_revision integer;
ALTER TABLE clickman_chunks ADD COLUMN segment_indexed boolean NOT NULL DEFAULT false;
CREATE INDEX clickman_archive_chunks ON clickman_chunks(project_id,event_name_id,day,seq) WHERE NOT segment_indexed;
CREATE INDEX clickman_raw_segment_seed ON clickman_events(project_id,origin,event,message_id) WHERE origin='host' OR (origin='event' AND rotated_at IS NULL);
UPDATE clickman_projects SET settings=jsonb_set(settings,'{segment_mode}','"shadow"');

CREATE TABLE clickman_segment_sources (
 project_id uuid NOT NULL REFERENCES clickman_projects ON DELETE CASCADE, confirmed boolean NOT NULL,
 event text NOT NULL, phase text NOT NULL DEFAULT 'raw', cursor_id uuid, coverage_from timestamptz NOT NULL,
 served_at timestamptz NOT NULL DEFAULT '-infinity',
 PRIMARY KEY(project_id,confirmed,event)
);
CREATE TABLE clickman_segment_dependencies (
 project_id uuid NOT NULL, segment_id uuid NOT NULL, revision integer NOT NULL,
 confirmed boolean NOT NULL, event text NOT NULL, predicates jsonb NOT NULL,
 PRIMARY KEY(project_id,confirmed,event,segment_id),
 FOREIGN KEY(project_id,segment_id) REFERENCES clickman_segments(project_id,id) ON DELETE CASCADE
);
-- Only subscribed event names have an actor-oriented index. The inbox flag is on the
-- fact itself so a retry, pruning of the raw inbox or a late commit cannot skip a fact.
CREATE TABLE clickman_segment_facts (
 project_id uuid NOT NULL, confirmed boolean NOT NULL, message_id uuid NOT NULL,
 actor_id bigint NOT NULL, event text NOT NULL, occurred_at timestamptz NOT NULL,
 fields jsonb NOT NULL, source text, seq bigint GENERATED ALWAYS AS IDENTITY,
 pending boolean NOT NULL, accepted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(project_id,confirmed,message_id),
 FOREIGN KEY(project_id,actor_id) REFERENCES clickman_actors(project_id,id) ON DELETE CASCADE
);
CREATE INDEX clickman_actor_history ON clickman_segment_facts(project_id,actor_id,confirmed,event,occurred_at);
CREATE INDEX clickman_pending_facts ON clickman_segment_facts(project_id,(actor_id % 4),seq) WHERE pending;
CREATE INDEX clickman_source_backlog ON clickman_segment_facts(project_id,source,accepted_at) WHERE pending;
CREATE INDEX clickman_facts_expiry ON clickman_segment_facts(project_id,occurred_at) WHERE NOT pending;
-- Reference and worker evaluations can coexist while an edited rule builds.
ALTER TABLE clickman_segment_entries DROP CONSTRAINT clickman_segment_entries_project_id_segment_id_actor_id_fkey,
  ADD FOREIGN KEY(project_id,segment_id) REFERENCES clickman_segments(project_id,id) ON DELETE CASCADE,
  ADD FOREIGN KEY(project_id,actor_id) REFERENCES clickman_actors(project_id,id) ON DELETE CASCADE,
  ALTER COLUMN id SET DEFAULT gen_random_uuid(), ALTER COLUMN payload SET DEFAULT '{}',
  ADD COLUMN published boolean NOT NULL DEFAULT true, ADD COLUMN qualified_at timestamptz,
  ADD COLUMN bulk boolean NOT NULL DEFAULT false;
ALTER TABLE clickman_segment_members DROP CONSTRAINT clickman_segment_members_pkey,
  ADD COLUMN candidate boolean NOT NULL DEFAULT false, ADD COLUMN due_at timestamptz,
  ALTER COLUMN entered_at SET DEFAULT now(),
  ADD PRIMARY KEY(project_id,segment_id,revision,actor_id,candidate);
CREATE INDEX clickman_segment_timer ON clickman_segment_members(project_id,(actor_id % 4),due_at) WHERE due_at IS NOT NULL;
CREATE INDEX clickman_worker_evaluated ON clickman_segment_members(project_id,segment_id,revision,evaluated_at DESC) WHERE candidate;
CREATE INDEX clickman_transitions_due ON clickman_segment_entries(project_id,bulk,created_at,actor_id,ordinal,id) WHERE NOT published;
DROP TRIGGER campaign_segment_entry ON clickman_segment_entries;
CREATE TRIGGER campaign_segment_entry AFTER INSERT ON clickman_segment_entries FOR EACH ROW WHEN (NEW.published)
  EXECUTE FUNCTION clickman_campaign_segment_entry();
CREATE TRIGGER campaign_entry_published AFTER UPDATE OF published ON clickman_segment_entries FOR EACH ROW WHEN (NEW.published AND NOT OLD.published)
  EXECUTE FUNCTION clickman_campaign_segment_entry();

CREATE TABLE clickman_worker_jobs (
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(), project_id uuid NOT NULL REFERENCES clickman_projects ON DELETE CASCADE,
 kind text NOT NULL, lane text, segment_id uuid, status text NOT NULL DEFAULT 'pending',
 attempts integer NOT NULL DEFAULT 0, next_at timestamptz DEFAULT clock_timestamp(), error text,
 lease uuid, lease_until timestamptz, created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 data jsonb NOT NULL DEFAULT '{}',
 UNIQUE(project_id,lane), UNIQUE(project_id,segment_id),
 FOREIGN KEY(project_id,segment_id) REFERENCES clickman_segments(project_id,id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX clickman_one_refresh ON clickman_worker_jobs(project_id) WHERE kind='refresh' AND status IN ('pending','running');
CREATE INDEX clickman_jobs_by_kind ON clickman_worker_jobs(project_id,kind,status);

CREATE FUNCTION clickman_retire_segment_source() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 UPDATE clickman_segment_sources s SET phase='dormant',cursor_id=NULL WHERE s.project_id=OLD.project_id AND s.confirmed=OLD.confirmed AND s.event=OLD.event
 AND NOT EXISTS(SELECT FROM clickman_segment_dependencies d WHERE d.project_id=s.project_id AND d.confirmed=s.confirmed AND d.event=s.event);
 RETURN NULL;
END $$;
CREATE TRIGGER segment_dependency_removed AFTER DELETE ON clickman_segment_dependencies FOR EACH ROW EXECUTE FUNCTION clickman_retire_segment_source();
-- Identical missing/null and list-of-alternatives semantics to analytics::Step::matches.
CREATE FUNCTION clickman_matches_steps(fields jsonb,predicates jsonb) RETURNS boolean LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
 SELECT EXISTS(SELECT FROM jsonb_array_elements(predicates) predicate WHERE NOT EXISTS(
    SELECT FROM jsonb_each(predicate) kv WHERE NOT CASE WHEN jsonb_typeof(kv.value)='array'
    THEN EXISTS(SELECT FROM jsonb_array_elements(kv.value) v WHERE v=COALESCE(fields->kv.key,'null'::jsonb))
    ELSE kv.value=COALESCE(fields->kv.key,'null'::jsonb) END))
$$;
CREATE FUNCTION clickman_capture_segment_facts(p uuid, trusted boolean, rows jsonb, live boolean) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
 IF jsonb_array_length(rows)=0 THEN RETURN; END IF;
 INSERT INTO clickman_actors(project_id,external_id,first_seen_on,has_events)
 SELECT p,external_id,min(occurred_at AT TIME ZONE 'UTC')::date,false
 FROM jsonb_to_recordset(rows) n(external_id text,occurred_at timestamptz) GROUP BY external_id ORDER BY external_id
 ON CONFLICT(project_id,external_id) DO NOTHING;
 INSERT INTO clickman_segment_facts(project_id,confirmed,message_id,actor_id,event,occurred_at,fields,source,pending)
 SELECT p,trusted,n.id,a.id,n.event,n.occurred_at,COALESCE(n.fields,'{}'),n.source,
 live AND EXISTS(SELECT FROM clickman_segment_dependencies d WHERE d.project_id=p AND d.confirmed=trusted AND d.event=n.event AND clickman_matches_steps(COALESCE(n.fields,'{}'),d.predicates))
 FROM jsonb_to_recordset(rows) n(id uuid,external_id text,event text,occurred_at timestamptz,fields jsonb,source text)
 JOIN clickman_actors a ON a.project_id=p AND a.external_id=n.external_id
 ORDER BY n.occurred_at,n.id ON CONFLICT DO NOTHING;
END $$;
CREATE FUNCTION clickman_event_fields(props jsonb,context jsonb) RETURNS jsonb LANGUAGE sql IMMUTABLE AS $$
 SELECT jsonb_strip_nulls(props || COALESCE((SELECT jsonb_object_agg('context.'||key,value) FROM jsonb_each(context)),'{}'))
$$;
CREATE FUNCTION clickman_segment_track() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE grp record;
BEGIN
 FOR grp IN SELECT n.project_id,s.confirmed,jsonb_agg(jsonb_build_object('id',n.message_id,'external_id',n.external_id,
   'event',n.event,'source',n.source,'occurred_at',n.occurred_at,'fields',clickman_event_fields(n.properties,n.context))) AS rows
   FROM accepted n JOIN clickman_segment_sources s ON s.project_id=n.project_id AND s.confirmed=(n.origin='host') AND s.event=n.event AND s.phase<>'dormant'
   WHERE n.origin IN ('event','host') AND n.external_id<>'*' GROUP BY n.project_id,s.confirmed
 LOOP PERFORM clickman_capture_segment_facts(grp.project_id,grp.confirmed,grp.rows,true); END LOOP;
 RETURN NULL;
END $$;
CREATE TRIGGER segment_track AFTER INSERT ON clickman_events REFERENCING NEW TABLE AS accepted FOR EACH STATEMENT EXECUTE FUNCTION clickman_segment_track();

CREATE FUNCTION clickman_lane_ready(p uuid,l text,at_time timestamptz) RETURNS boolean LANGUAGE sql STABLE AS $$
 SELECT NOT EXISTS(SELECT FROM clickman_worker_jobs WHERE project_id=p AND lane=l
   AND (next_at IS NULL OR (attempts>0 AND next_at>at_time) OR lease_until>clock_timestamp()))
$$;
