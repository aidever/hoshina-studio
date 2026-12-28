CREATE TABLE IF NOT EXISTS mcp_settings (
  id INTEGER PRIMARY KEY CHECK (id=1), enabled INTEGER NOT NULL DEFAULT 0, epoch INTEGER NOT NULL DEFAULT 1
);
INSERT OR IGNORE INTO mcp_settings(id) VALUES (1);

CREATE TABLE IF NOT EXISTS mcp_connections (
  id TEXT PRIMARY KEY, secret_hash TEXT UNIQUE, name TEXT NOT NULL, epoch INTEGER NOT NULL DEFAULT 1,
  source_ids TEXT NOT NULL, publication_ids TEXT NOT NULL, vpn INTEGER NOT NULL,
  allow_changes INTEGER NOT NULL, allow_probes INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, revoked_at INTEGER
);
CREATE TABLE IF NOT EXISTS mcp_changes (
  id TEXT PRIMARY KEY, connection_id TEXT NOT NULL REFERENCES mcp_connections(id),
  epoch INTEGER NOT NULL, server_epoch INTEGER NOT NULL, request_id TEXT NOT NULL,
  ticket_hash TEXT NOT NULL UNIQUE, action TEXT NOT NULL, fingerprint TEXT NOT NULL,
  preview TEXT NOT NULL, status TEXT NOT NULL, created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL, receipt TEXT, result TEXT, rollback TEXT, rolled_back_at INTEGER,
  UNIQUE(connection_id, request_id)
);
-- A decision records the actual management account and exact candidate.
-- The immutable change owns the selected targets; this record never copies them.
CREATE TABLE IF NOT EXISTS mcp_reviews (
  change_id TEXT PRIMARY KEY NOT NULL REFERENCES mcp_changes(id),
  reviewer TEXT NOT NULL, decision TEXT NOT NULL CHECK(decision IN ('approve','reject')),
  decided_at INTEGER NOT NULL, fingerprint TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS mcp_recent ON mcp_changes(created_at DESC);
CREATE INDEX IF NOT EXISTS mcp_pending ON mcp_changes(connection_id,status,expires_at);
-- Never inherit a grant by recreating a different object under the same ID.
CREATE TRIGGER IF NOT EXISTS mcp_retire_target AFTER DELETE ON records
WHEN OLD.kind IN ('profile','subscription')
BEGIN
  UPDATE mcp_connections SET revoked_at=unixepoch(),epoch=epoch+1,secret_hash=NULL
   WHERE revoked_at IS NULL AND OLD.id IN (SELECT value FROM json_each(
     CASE WHEN OLD.kind='profile' THEN publication_ids ELSE source_ids END));
END;
CREATE TRIGGER IF NOT EXISTS mcp_retire_grant AFTER UPDATE OF epoch ON mcp_connections
BEGIN
  UPDATE mcp_changes SET status='cancelled',receipt='连接已失效，未执行'
    WHERE connection_id=NEW.id AND status IN ('pending_approval','queued');
END;
-- Recovery is intentionally conservative. No automatic replay of external effects.
UPDATE mcp_changes SET status='stale',receipt='执行前服务重启，请重新试算' WHERE status='queued';
UPDATE mcp_changes SET status='unknown_runtime',receipt='执行中服务重启，请核对实际状态，未自动重试' WHERE status='running';

CREATE TABLE IF NOT EXISTS record_trash (
  kind TEXT NOT NULL CHECK(kind IN ('profile','subscription')), id TEXT NOT NULL,
  data TEXT NOT NULL, deleted_at TEXT NOT NULL, PRIMARY KEY(kind,id)
);
-- Recreating an ID while its former record is recoverable would reassign
-- subscription URLs/tokens. Restoration removes the tombstone transactionally.
CREATE TRIGGER IF NOT EXISTS reserve_recycled_target BEFORE INSERT ON records
WHEN NEW.kind IN ('profile','subscription')
 AND EXISTS(SELECT 1 FROM record_trash WHERE kind=NEW.kind AND id=NEW.id)
BEGIN
  SELECT RAISE(ABORT,'RECYCLED_ID');
END;
