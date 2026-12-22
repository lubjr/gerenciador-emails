-- Migration 6: the classifications and each email's triage (M3-12). A
-- migration already on main is never edited.

-- Where the triage of an email stands: 'pending' until it is classified,
-- 'done' once its classification is kept, 'stopped' while a configuration
-- error keeps the AI from answering. NULL for an email the triage does not
-- look at: one that arrived in another folder, or outside the followed
-- ones.
ALTER TABLE emails ADD COLUMN triage TEXT CHECK (triage IN ('pending', 'done', 'stopped'));

-- The emails already in the inbox wait for the triage.
UPDATE emails SET triage = 'pending'
WHERE outside_tracked = 0
  AND shown_folder_id IN (SELECT id FROM folders WHERE role = 'inbox');

-- The pending emails, in arrival order.
CREATE INDEX emails_pending_triage ON emails (account_id, received_at, id)
WHERE triage = 'pending';

-- One classification per email. It is never redone here: reclassifying is
-- M4's.
CREATE TABLE classifications (
    email_id INTEGER PRIMARY KEY REFERENCES emails (id),
    category TEXT NOT NULL CHECK (
        category IN ('importante', 'vale-uma-olhada', 'promocoes-e-avisos', 'perigosos')
    ),
    -- The layer that decided (Arq 6.1), or the monthly cost cap ('teto',
    -- M3-16), which sends an email that would need the AI to Vale uma
    -- olhada without calling it: no model, tokens or confidence.
    layer TEXT NOT NULL CHECK (
        layer IN ('seguranca', 'listas', 'protegidos', 'cabecalho', 'regras-locais', 'ia',
                  'teto')
    ),
    -- How sure the AI was, from 0 to 1, when the AI decided.
    confidence REAL CHECK (confidence BETWEEN 0 AND 1),
    -- The reason shown to the person (RF11). The AI's may quote the email:
    -- it is shown as plain text and never logged.
    reason TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (
        kind IN ('dinheiro', 'conta-e-seguranca', 'documentos', 'meus-projetos',
                 'interesse-pessoal', 'promocao', 'newsletter', 'vagas', 'rede-social',
                 'novidades-de-produto', 'golpe', 'outro')
    ),
    -- An access or verification code (RN11).
    code INTEGER NOT NULL CHECK (code IN (0, 1)),
    -- The model and the tokens of the call, only when the AI decided
    -- (RF31).
    model TEXT,
    input_tokens INTEGER CHECK (input_tokens >= 0),
    output_tokens INTEGER CHECK (output_tokens >= 0),
    thinking_tokens INTEGER CHECK (thinking_tokens >= 0),
    classified_at TEXT NOT NULL,
    CHECK ((layer = 'ia') = (model IS NOT NULL)),
    CHECK (
        (model IS NULL) = (input_tokens IS NULL)
        AND (model IS NULL) = (output_tokens IS NULL)
        AND (model IS NULL) = (thinking_tokens IS NULL)
    ),
    CHECK (layer = 'ia' OR confidence IS NULL),
    -- The cost cap only ever sends to Vale uma olhada (RN01).
    CHECK (layer <> 'teto' OR category = 'vale-uma-olhada')
) STRICT;
