-- Migration 7: when an access code leaves the inbox (RN11, M3-14). A
-- migration already on main is never edited.

-- The time an access code stops being worth keeping in sight: its arrival
-- plus the hours of the configuration. Only a code has one. It is cleared
-- once the code's move to Promoções e avisos is queued, so a code the
-- person brings back stays where they put it.
ALTER TABLE classifications ADD COLUMN leaves_at TEXT CHECK (leaves_at IS NULL OR code = 1);

-- The codes still waiting to leave, soonest first.
CREATE INDEX classifications_leaving ON classifications (leaves_at)
WHERE leaves_at IS NOT NULL;
