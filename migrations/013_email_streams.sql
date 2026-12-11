CREATE TABLE clickman_mail_connections (
    project_id uuid NOT NULL REFERENCES clickman_projects ON DELETE CASCADE,
    adapter text NOT NULL, id uuid NOT NULL DEFAULT gen_random_uuid(), credential bytea NOT NULL,
    PRIMARY KEY(project_id,adapter)
);
CREATE TABLE clickman_mail_streams (
    project_id uuid NOT NULL REFERENCES clickman_projects ON DELETE CASCADE,
    key text NOT NULL, name text NOT NULL, class text NOT NULL, adapter text NOT NULL, external_id text NOT NULL,
    PRIMARY KEY(project_id,key), UNIQUE(project_id,adapter,external_id)
);
-- Keep previous bindings for delayed provider receipts and existing releases.
CREATE TABLE clickman_mail_bindings (
    project_id uuid NOT NULL, adapter text NOT NULL, external_id text NOT NULL, stream text NOT NULL,
    PRIMARY KEY(project_id,adapter,external_id),
    FOREIGN KEY(project_id,stream) REFERENCES clickman_mail_streams(project_id,key) ON DELETE CASCADE
);
CREATE TABLE clickman_mail_suppressions (
    project_id uuid NOT NULL, stream text NOT NULL, address_hash bytea NOT NULL,
    suppressed boolean NOT NULL, changed_at timestamptz NOT NULL,
    PRIMARY KEY(project_id,stream,address_hash),
    FOREIGN KEY(project_id,stream) REFERENCES clickman_mail_streams(project_id,key) ON DELETE CASCADE
);
-- Standalone hosts provision private delivery addresses through the operator API.
CREATE TABLE clickman_mail_contacts (
    project_id uuid NOT NULL REFERENCES clickman_projects ON DELETE CASCADE,
    recipient text NOT NULL, address text NOT NULL, marketing boolean NOT NULL,
    PRIMARY KEY(project_id,recipient)
);
CREATE INDEX clickman_mail_contact_address ON clickman_mail_contacts(project_id,lower(address));
