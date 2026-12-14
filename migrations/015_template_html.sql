-- Null for legacy versions, plain text and templates compiled after Liquid evaluation.
ALTER TABLE clickman_message_templates ADD COLUMN compiled_html text;
