-- Server-prepared fields shared by every recipient of this template version.
ALTER TABLE clickman_message_templates ADD COLUMN compiled jsonb;
