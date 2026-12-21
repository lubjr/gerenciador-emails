-- Migration 1: the mirror of the mailbox (M2-02).
-- A migration already on main is never edited: change it with the next one.
-- Dates are RFC 3339 text in UTC. Yes or no values are 0 and 1.

-- A connected mail account.
CREATE TABLE accounts (
    id INTEGER PRIMARY KEY,
    provider TEXT NOT NULL CHECK (provider IN ('outlook')),
    -- The account's ID at the provider, so two accounts never mix.
    provider_account_id TEXT NOT NULL,
    UNIQUE (provider, provider_account_id)
) STRICT;

-- The folders the app follows, by the role of each.
CREATE TABLE folders (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    role TEXT NOT NULL CHECK (role IN ('inbox', 'deleted', 'look', 'promotions', 'dangerous')),
    -- The folder's ID at the provider. It changes if the folder is deleted
    -- and made again.
    provider_id TEXT NOT NULL,
    UNIQUE (account_id, role),
    UNIQUE (account_id, provider_id)
) STRICT;

-- A mirrored email. Nothing is deleted in M2: an email that leaves the
-- followed folders is marked in outside_tracked.
CREATE TABLE emails (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    -- The immutable ID at the provider.
    provider_id TEXT NOT NULL,
    -- The folder the provider reported in the delta. Only the delta changes it.
    outlook_folder_id INTEGER NOT NULL REFERENCES folders (id),
    -- The folder the app shows. The operation queue changes it at once.
    shown_folder_id INTEGER NOT NULL REFERENCES folders (id),
    outside_tracked INTEGER NOT NULL DEFAULT 0 CHECK (outside_tracked IN (0, 1)),
    received_at TEXT NOT NULL,
    sender_name TEXT NOT NULL,
    sender_address TEXT NOT NULL,
    subject TEXT NOT NULL,
    -- Size in bytes, when the provider gives it.
    size INTEGER CHECK (size >= 0),
    has_attachments INTEGER NOT NULL CHECK (has_attachments IN (0, 1)),
    web_link TEXT NOT NULL,
    list_unsubscribe TEXT,
    -- The Authentication-Results headers, in order, as a JSON list.
    authentication_results TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(authentication_results)),
    UNIQUE (account_id, provider_id)
) STRICT;

-- A folder's list, newest first.
CREATE INDEX emails_by_shown_folder ON emails (shown_folder_id, received_at DESC);

-- Bodies live apart, so the list never loads them.
CREATE TABLE bodies (
    email_id INTEGER PRIMARY KEY REFERENCES emails (id),
    is_html INTEGER NOT NULL CHECK (is_html IN (0, 1)),
    content TEXT NOT NULL
) STRICT;

-- Where each folder's incremental read stopped.
CREATE TABLE delta_state (
    folder_id INTEGER PRIMARY KEY REFERENCES folders (id),
    cursor TEXT NOT NULL
) STRICT;

-- The operation queue: the app moves at once (shown_folder_id) and the
-- provider later. A finished operation stays marked, so the next delta
-- does not take the move for the user's own.
CREATE TABLE operations (
    id INTEGER PRIMARY KEY,
    email_id INTEGER NOT NULL REFERENCES emails (id),
    kind TEXT NOT NULL CHECK (kind IN ('move')),
    from_folder_id INTEGER NOT NULL REFERENCES folders (id),
    to_folder_id INTEGER NOT NULL REFERENCES folders (id),
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'done', 'discarded')),
    created_at TEXT NOT NULL,
    finished_at TEXT
) STRICT;

CREATE INDEX operations_pending ON operations (state, id);

-- The first organization of the last 30 days, one per account.
CREATE TABLE first_organization (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    since TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'paused', 'finished')),
    done INTEGER NOT NULL DEFAULT 0 CHECK (done >= 0),
    total INTEGER NOT NULL DEFAULT 0 CHECK (total >= 0)
) STRICT;

-- Search by sender and subject. The index keeps only the terms: the text
-- stays in emails, and the triggers keep the two in step.
CREATE VIRTUAL TABLE email_search USING fts5 (
    sender_name,
    sender_address,
    subject,
    content = 'emails',
    content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER emails_search_insert AFTER INSERT ON emails BEGIN
    INSERT INTO email_search (rowid, sender_name, sender_address, subject)
    VALUES (new.id, new.sender_name, new.sender_address, new.subject);
END;

CREATE TRIGGER emails_search_delete AFTER DELETE ON emails BEGIN
    INSERT INTO email_search (email_search, rowid, sender_name, sender_address, subject)
    VALUES ('delete', old.id, old.sender_name, old.sender_address, old.subject);
END;

CREATE TRIGGER emails_search_update AFTER UPDATE OF sender_name, sender_address, subject ON emails BEGIN
    INSERT INTO email_search (email_search, rowid, sender_name, sender_address, subject)
    VALUES ('delete', old.id, old.sender_name, old.sender_address, old.subject);
    INSERT INTO email_search (rowid, sender_name, sender_address, subject)
    VALUES (new.id, new.sender_name, new.sender_address, new.subject);
END;
