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

-- Steps that only a newer version of the app understands. Read after updating.
CREATE TABLE IF NOT EXISTS later_steps (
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
    author   BLOB, -- Known once we have read it.
    -- What was inside, if only a newer version of the app understands it. Read again after updating.
    -- Empty if there was no room for it, so it is asked for again then.
    newer    BLOB
) STRICT;

-- Without these, every new message means reading every stored one.
CREATE INDEX IF NOT EXISTS posts_by_step ON posts (state, step);
CREATE INDEX IF NOT EXISTS posts_carried ON posts (id) WHERE body IS NOT NULL;
CREATE INDEX IF NOT EXISTS posts_by_age ON posts (received) WHERE body IS NOT NULL;
CREATE INDEX IF NOT EXISTS posts_received ON posts (received, id);
CREATE INDEX IF NOT EXISTS posts_by_author ON posts (author, received, state);
-- With the length, so their total size can be found without reading them.
CREATE INDEX IF NOT EXISTS posts_newer ON posts (author, length(newer)) WHERE newer IS NOT NULL;

-- Readable history. `tag` is a hash of the whole message, which stops duplicates. `order.rs`
-- decides the place, which is `at`, `turn`, `sent` and `tag`, compared in that order.
CREATE TABLE IF NOT EXISTS messages (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    author  BLOB NOT NULL,
    id      BLOB NOT NULL,
    sent    INTEGER NOT NULL,
    -- The latest time its author had seen in anyone else's message.
    seen    INTEGER,
    -- 1 if a message that names it shows that `sent` is wrong.
    wrong   INTEGER NOT NULL DEFAULT 0,
    text    TEXT NOT NULL,
    held    INTEGER NOT NULL DEFAULT 0,
    tag     BLOB NOT NULL UNIQUE,
    at      INTEGER NOT NULL,
    turn    INTEGER NOT NULL,
    -- When it reached this device. Never used for the order, since it differs between devices.
    arrived INTEGER NOT NULL,
    -- 1 if it went above what was already here, until the person has been shown it. Then 2.
    late    INTEGER NOT NULL DEFAULT 0,
    -- 1 while no other message names it.
    newest  INTEGER NOT NULL DEFAULT 1,
    -- 1 if this is only its label, because the rest needs a newer version of the app. See `Label`.
    partly  INTEGER NOT NULL DEFAULT 0,
    -- The usual one is the channel that every group has.
    channel BLOB NOT NULL DEFAULT x'00000000000000000000000000000000',
    -- What it answers, and whom it names.
    more    BLOB,
    -- 1 if it names the person whose profile this is, and 2 if it answers them.
    for_me  INTEGER NOT NULL DEFAULT 0
) STRICT;

-- Which messages went when the person deleted a chat, by their `tag`. If they come back to that group,
-- someone may send one again for somebody else. Stays when a group is deleted.
CREATE TABLE IF NOT EXISTS deleted (
    tag BLOB PRIMARY KEY
) STRICT, WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS messages_by_id ON messages (author, id);
CREATE INDEX IF NOT EXISTS messages_by_author ON messages (author, at);
CREATE INDEX IF NOT EXISTS messages_waiting ON messages (author) WHERE held = 0;
CREATE INDEX IF NOT EXISTS messages_by_place ON messages (channel, at, turn, sent, tag);
CREATE INDEX IF NOT EXISTS messages_newest ON messages (channel, at, turn, sent, tag) WHERE newest = 1;
CREATE INDEX IF NOT EXISTS messages_late ON messages (channel, at, turn, sent, tag) WHERE late = 1;
-- What came since a number is found and counted here, without reading the messages.
CREATE INDEX IF NOT EXISTS messages_by_channel ON messages (channel, seq, late, author);

CREATE INDEX IF NOT EXISTS messages_for_me ON messages (channel, seq) WHERE for_me > 0;

-- Which messages each one comes after. `before` may not have arrived yet. It only counts if it is in
-- the same channel, so nothing in one channel depends on another.
CREATE TABLE IF NOT EXISTS follows (
    before  BLOB NOT NULL,
    tag     BLOB NOT NULL,
    channel BLOB NOT NULL DEFAULT x'00000000000000000000000000000000',
    PRIMARY KEY (before, tag)
) STRICT, WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS follows_by_tag ON follows (tag, before);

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

-- A message starts with its version, its kind and its random ID, so this finds its other copies.
CREATE INDEX IF NOT EXISTS sent_by_start ON sent (substr(message, 1, 18));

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

-- Where each person could be reached, now and before. An old copy of a profile answers where it did
-- then, so a few earlier ones are kept.
CREATE TABLE IF NOT EXISTS addresses (
    member   BLOB NOT NULL,
    endpoint BLOB NOT NULL,
    relay    TEXT NOT NULL,
    since    INTEGER NOT NULL,
    PRIMARY KEY (member, endpoint)
) STRICT;

-- The latest one of each member that they signed, to pass on to whoever missed it.
CREATE TABLE IF NOT EXISTS signed_addresses (
    member BLOB PRIMARY KEY,
    since  INTEGER NOT NULL,
    record BLOB NOT NULL
) STRICT;

-- What each member wants to be called, as they signed it, to pass on. Our own is among them.
CREATE TABLE IF NOT EXISTS signed_names (
    member BLOB PRIMARY KEY,
    name   TEXT NOT NULL,
    since  INTEGER NOT NULL,
    record BLOB NOT NULL
) STRICT;

-- Who asked to be taken out of the group, as they signed it, to pass on. Our own is among them. It may
-- be from before they came back. See `Engine::is_leaving`.
CREATE TABLE IF NOT EXISTS leaves (
    member BLOB PRIMARY KEY,
    record BLOB NOT NULL
) STRICT;

-- The picture each member chose, as they signed it, to pass on. Our own is among them. The record is
-- last, so that reading the dates does not read the pictures.
CREATE TABLE IF NOT EXISTS signed_pictures (
    member BLOB PRIMARY KEY,
    since  INTEGER NOT NULL,
    -- Not if they took it away.
    has_image INTEGER NOT NULL,
    record BLOB NOT NULL
) STRICT;

-- Others who may know our own address, besides everyone in the group since we told it. Once one of
-- them is not a member, we need another.
CREATE TABLE IF NOT EXISTS knows_address (
    member BLOB PRIMARY KEY
) STRICT;

-- Members who have not shown that they know our latest address, and the one they know. If theirs
-- changed too while we were apart, neither of us could find the other, so we go back to it at times.
CREATE TABLE IF NOT EXISTS not_heard (
    member BLOB PRIMARY KEY,
    secret BLOB NOT NULL,
    since  INTEGER NOT NULL
) STRICT;

-- Whom we removed, or let in on a version that lost, and still have to tell. Nobody else will, and they cannot reach anyone.
CREATE TABLE IF NOT EXISTS to_tell (
    member BLOB PRIMARY KEY,
    since  INTEGER NOT NULL,
    -- How often we called, and how often their app answered.
    tries  INTEGER NOT NULL DEFAULT 0,
    knocks INTEGER NOT NULL DEFAULT 0,
    next   INTEGER NOT NULL
) STRICT;

-- The channels we know of. The log says which ones there are now, and this is for the others: what
-- they were called, and when we learned that they were deleted.
CREATE TABLE IF NOT EXISTS channels (
    id      BLOB PRIMARY KEY,
    name    TEXT NOT NULL,
    deleted INTEGER,
    -- Who first wrote in it, if we have never heard that there is such a channel.
    unknown BLOB
) STRICT;

-- Channels that are there, or were and were deleted. What was written in any other is shown in the first
-- one. See `Log::real_channels`.
CREATE TABLE IF NOT EXISTS real_channels (
    id BLOB PRIMARY KEY
) STRICT;

-- The messages that are shown in the first one for that, by their tag, and where they say they are.
CREATE TABLE IF NOT EXISTS moved (
    tag     BLOB PRIMARY KEY,
    channel BLOB NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS moved_by_channel ON moved (channel);

-- Whose profile moved to another PC, and whether the person has been told.
CREATE TABLE IF NOT EXISTS moves (
    member BLOB PRIMARY KEY,
    -- Which copy of it counts now.
    copy   BLOB NOT NULL,
    number INTEGER NOT NULL,
    noted  INTEGER NOT NULL,
    seen   INTEGER NOT NULL
) STRICT;
