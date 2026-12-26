CREATE TABLE IF NOT EXISTS meta (
    name  TEXT PRIMARY KEY,
    value BLOB NOT NULL
) STRICT;

-- Community log entries. `payload` is the encrypted MLS commit and welcome.
CREATE TABLE IF NOT EXISTS steps (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    id      BLOB NOT NULL UNIQUE,
    signed  BLOB NOT NULL,
    payload BLOB
) STRICT;

-- Encrypted messages carried for others. `body` is cleared after 7 days; the ID stays so an
-- expired message is not accepted again.
CREATE TABLE IF NOT EXISTS posts (
    seq      INTEGER PRIMARY KEY AUTOINCREMENT,
    id       BLOB NOT NULL UNIQUE,
    step     BLOB NOT NULL,
    body     BLOB,
    received INTEGER NOT NULL,
    state    INTEGER NOT NULL,
    author   BLOB -- Known once we have read it.
) STRICT;

-- Without these, every new message means reading every stored one.
DROP INDEX IF EXISTS posts_by_state;
CREATE INDEX IF NOT EXISTS posts_by_step ON posts (state, step);
CREATE INDEX IF NOT EXISTS posts_carried ON posts (id) WHERE body IS NOT NULL;
CREATE INDEX IF NOT EXISTS posts_by_age ON posts (received) WHERE body IS NOT NULL;
CREATE INDEX IF NOT EXISTS posts_received ON posts (received, id);
CREATE INDEX IF NOT EXISTS posts_by_author ON posts (author, received, state);

-- Readable history. The author and message ID together stop duplicates.
CREATE TABLE IF NOT EXISTS messages (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    author  BLOB NOT NULL,
    id      BLOB NOT NULL,
    sent    INTEGER NOT NULL,
    text    TEXT NOT NULL,
    held    INTEGER NOT NULL DEFAULT 0,
    UNIQUE (author, id)
) STRICT;

CREATE INDEX IF NOT EXISTS messages_waiting ON messages (author) WHERE held = 0;

-- Members who say that a message we have read replaces this post, which we could not read. They may
-- be lying, so we still ask for it, but tell its author.
CREATE TABLE IF NOT EXISTS answered (
    post     BLOB NOT NULL,
    author   BLOB NOT NULL,
    received INTEGER NOT NULL,
    -- 1 if they only said which posts carried the same message, and we have read none of them.
    lacking  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (post, author)
) STRICT;

CREATE INDEX IF NOT EXISTS answered_by_age ON answered (received);
CREATE INDEX IF NOT EXISTS answered_by_author ON answered (author);

-- Which of our own messages each encrypted post carried, so it can be sent again after a split.
CREATE TABLE IF NOT EXISTS sent (
    post    BLOB PRIMARY KEY,
    message BLOB NOT NULL,
    step    BLOB NOT NULL
) STRICT;

-- A message starts with its random ID, so this finds its other copies.
CREATE INDEX IF NOT EXISTS sent_by_start ON sent (substr(message, 1, 17));

-- When each past epoch was replaced, so its keys can be deleted 7 days later.
CREATE TABLE IF NOT EXISTS epochs (
    ended INTEGER NOT NULL
) STRICT;

-- Our own posts that other members could not read, until we can send them again.
CREATE TABLE IF NOT EXISTS requests (
    member  BLOB NOT NULL,
    post    BLOB NOT NULL,
    -- 1 if they know which posts carried the same message, and have read none of them.
    lacking INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (member, post)
) STRICT;

CREATE TABLE IF NOT EXISTS invites (
    fingerprint BLOB PRIMARY KEY,
    expires     INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS contacts (
    member   BLOB PRIMARY KEY,
    name     TEXT,
    endpoint BLOB,
    relay    TEXT,
    verified INTEGER NOT NULL DEFAULT 0,
    -- When they say they moved to this address, so an older one that arrives late is ignored.
    since    INTEGER NOT NULL DEFAULT 0
) STRICT;
