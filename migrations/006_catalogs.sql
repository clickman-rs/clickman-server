-- One event catalog per project source, replaced as a whole on every save.
CREATE TABLE clickman_catalogs (
 project_id uuid NOT NULL REFERENCES clickman_projects(id) ON DELETE CASCADE,
 source text NOT NULL,
 catalog jsonb NOT NULL,
 saved_at timestamptz NOT NULL,
 PRIMARY KEY(project_id, source)
);
