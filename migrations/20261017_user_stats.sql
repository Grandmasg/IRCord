-- Per-nick chatstatistieken voor !stats (nick = lowercase). Telt door vanaf de IRC-events;
-- woorden/tekens/regels/actions worden eenmalig uit de bestaande chatlog overgenomen.
CREATE TABLE IF NOT EXISTS user_stats (
    nick    TEXT PRIMARY KEY,
    display TEXT NOT NULL,
    words   INTEGER NOT NULL DEFAULT 0,
    chars   INTEGER NOT NULL DEFAULT 0,
    lines   INTEGER NOT NULL DEFAULT 0,
    actions INTEGER NOT NULL DEFAULT 0,
    joins   INTEGER NOT NULL DEFAULT 0,
    parts   INTEGER NOT NULL DEFAULT 0,
    quits   INTEGER NOT NULL DEFAULT 0,
    nicks   INTEGER NOT NULL DEFAULT 0,
    kicks   INTEGER NOT NULL DEFAULT 0,
    kicked  INTEGER NOT NULL DEFAULT 0,
    modes   INTEGER NOT NULL DEFAULT 0,
    topics  INTEGER NOT NULL DEFAULT 0,
    smiles  INTEGER NOT NULL DEFAULT 0,
    swears  INTEGER NOT NULL DEFAULT 0
);

INSERT OR IGNORE INTO user_stats (nick, display, words, chars, lines, actions)
SELECT lower(author), max(author),
       SUM(length(m) - length(replace(m, ' ', '')) + 1),
       SUM(length(m)),
       COUNT(*),
       SUM(act)
FROM (
    SELECT author, act, trim(m) AS m
    FROM (
        SELECT author,
               (message LIKE char(1) || 'ACTION%') AS act,
               replace(replace(message, char(1) || 'ACTION ', ''), char(1), '') AS m
        FROM chat_history
        WHERE lower(author) NOT IN ('ircord', 'monkeybot')
    )
    WHERE trim(m) <> ''
)
GROUP BY lower(author);
