CREATE TABLE IF NOT EXISTS policies(
    keyid TEXT PRIMARY KEY REFERENCES keys(id) ON DELETE CASCADE,
    consumer TEXT NOT NULL, models TEXT NOT NULL, rpm INTEGER NOT NULL, daily REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS by_key_time ON ledger(keyid,started);
CREATE INDEX IF NOT EXISTS billing_history ON events(meta->>'request',seq) WHERE meta->>'kind'='billing';
CREATE INDEX IF NOT EXISTS lease_history ON events(thread,seq) WHERE meta->>'kind' IN ('grant','release');
CREATE TRIGGER IF NOT EXISTS immutable_update BEFORE UPDATE ON events BEGIN
    SELECT RAISE(ABORT,'immutable event');
END;
CREATE TRIGGER IF NOT EXISTS immutable_delete BEFORE DELETE ON events BEGIN
    SELECT RAISE(ABORT,'immutable event');
END;
CREATE TRIGGER IF NOT EXISTS revoked BEFORE DELETE ON keys BEGIN
    INSERT INTO events(thread,at,meta) VALUES(NULL,unixepoch(),json_object('kind','revoked','keyid',OLD.id));
END;
CREATE TRIGGER IF NOT EXISTS granted AFTER INSERT ON leases BEGIN
    INSERT INTO events(thread,at,meta) VALUES(NEW.thread,unixepoch(),json_object('kind','grant','path',NEW.path,'writer',NEW.writer));
END;
CREATE TRIGGER IF NOT EXISTS transferred AFTER UPDATE ON leases BEGIN
    INSERT INTO events(thread,at,meta) VALUES(NEW.thread,unixepoch(),json_object('kind','grant','path',NEW.path,'writer',NEW.writer));
END;
CREATE TRIGGER IF NOT EXISTS released AFTER DELETE ON leases BEGIN
    INSERT INTO events(thread,at,meta) VALUES(OLD.thread,unixepoch(),json_object('kind','release','writer',OLD.writer));
END;
CREATE TRIGGER IF NOT EXISTS billed AFTER INSERT ON ledger BEGIN
    INSERT INTO events(thread,at,meta) VALUES(NULL,NEW.started,json_object('kind','billing','request',NEW.id,'owner',NEW.keyid,'details',json(NEW.details)));
END;
CREATE TRIGGER IF NOT EXISTS settled AFTER UPDATE ON ledger BEGIN
    INSERT INTO events(thread,at,meta) VALUES(NULL,NEW.started,json_object('kind','billing','request',NEW.id,'owner',NEW.keyid,'details',json(NEW.details)));
END;
CREATE VIEW IF NOT EXISTS billing AS
    SELECT meta->>'request' AS id, meta->>'owner' AS keyid, at AS started, meta->'details' AS details, max(seq) AS seq
    FROM events WHERE meta->>'kind'='billing' GROUP BY meta->>'request';
CREATE VIEW IF NOT EXISTS active_leases AS
    SELECT thread,meta->>'path' AS path,meta->>'writer' AS writer,max(seq) AS seq
    FROM events WHERE meta->>'kind' IN ('grant','release') GROUP BY thread HAVING meta->>'kind'='grant';
BEGIN IMMEDIATE;
INSERT INTO events(thread,at,meta)
    SELECT NULL,started,json_object('kind','billing','request',id,'owner',keyid,'details',json(details))
    FROM ledger WHERE NOT EXISTS(SELECT 1 FROM events WHERE meta->>'kind'='billing');
COMMIT;
CREATE TABLE IF NOT EXISTS worktrees(thread TEXT PRIMARY KEY, root TEXT NOT NULL, base TEXT NOT NULL);
