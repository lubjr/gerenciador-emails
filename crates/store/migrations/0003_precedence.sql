-- Migration 3: the Precedence header, for the bulk-mail signal of the
-- triage's layer 4 (Arq 6.1). A migration already on main is never edited.
--
-- Emails mirrored before this migration have no value: the header was not
-- kept, and they are not read again.
ALTER TABLE emails ADD COLUMN precedence TEXT;
