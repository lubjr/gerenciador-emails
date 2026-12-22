-- Migration 2: the inbox keeps syncing while the first organization is
-- paused (D29). A migration already on main is never edited.
--
-- The first organization keeps its own place in the inbox's first delta
-- read, so the normal sync can read the inbox's new emails with the
-- inbox's own cursor meanwhile. When the organization finishes, its cursor
-- becomes the inbox's. started_at is when it started: the normal sync of a
-- paused organization reads only the emails that arrived from then on.
ALTER TABLE first_organization ADD COLUMN cursor TEXT;
ALTER TABLE first_organization ADD COLUMN started_at TEXT;

-- An organization that has not finished kept its place in the inbox's
-- cursor: it moves to the new column, and the inbox starts a read of its
-- own. Its start was not recorded, so the new emails count from now: what
-- arrived before is read by the organization when it goes on.
UPDATE first_organization
SET cursor = (
        SELECT d.cursor FROM delta_state d JOIN folders f ON f.id = d.folder_id
        WHERE f.account_id = first_organization.account_id AND f.role = 'inbox'
    ),
    started_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
WHERE state <> 'finished';

DELETE FROM delta_state
WHERE folder_id IN (
    SELECT f.id FROM folders f JOIN first_organization o ON o.account_id = f.account_id
    WHERE f.role = 'inbox' AND o.state <> 'finished'
);
