-- Migration 5: the local rules (RN04). A migration already on main is
-- never edited.
CREATE TABLE local_rules (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    -- The sender's address, in lower case.
    sender TEXT NOT NULL,
    -- The subject pattern: lower case, without accents, numbers, month
    -- names, punctuation or "Re:" in front (triador_core::triage::local).
    subject_pattern TEXT NOT NULL CHECK (subject_pattern <> ''),
    category TEXT NOT NULL CHECK (
        category IN ('importante', 'vale-uma-olhada', 'promocoes-e-avisos', 'perigosos')
    ),
    -- Where the correction came from: the app or a move in Outlook. M6
    -- writes them; in M3 the table stays empty.
    origin TEXT NOT NULL CHECK (origin IN ('app', 'outlook')),
    added_at TEXT NOT NULL,
    UNIQUE (account_id, sender, subject_pattern)
) STRICT;
