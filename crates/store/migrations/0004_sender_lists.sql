-- Migration 4: the "sempre importante" and "sempre tirar da caixa" lists
-- (RF08). A migration already on main is never edited.
CREATE TABLE sender_lists (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    -- An address (with @) or a domain, in lower case, the domain in
    -- Punycode. One list per value: putting it on the other moves it.
    value TEXT NOT NULL,
    list TEXT NOT NULL CHECK (list IN ('important', 'remove')),
    -- Who put it there: the first setup or the person.
    origin TEXT NOT NULL CHECK (origin IN ('setup', 'user')),
    added_at TEXT NOT NULL,
    UNIQUE (account_id, value)
) STRICT;
