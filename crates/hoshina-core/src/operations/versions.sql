CREATE TABLE IF NOT EXISTS version_info(
 revision INTEGER PRIMARY KEY REFERENCES profile_history(revision) ON DELETE CASCADE,
 previous_revision INTEGER, origin TEXT NOT NULL, actor TEXT NOT NULL, message TEXT NOT NULL,
 dependencies TEXT, validation TEXT, generated TEXT
);
CREATE TABLE IF NOT EXISTS apply_receipts(
 connection_id TEXT, epoch INTEGER, request_id TEXT, digest TEXT NOT NULL, response TEXT NOT NULL,
 PRIMARY KEY(connection_id,epoch,request_id)
);
CREATE VIEW IF NOT EXISTS studio_dependencies AS
 SELECT json_object('template',json_extract(data,'$.template'),'script_tools',json_extract(data,'$.script_tools'),'rule_lists',json_extract(data,'$.rule_lists')) AS deps
 FROM records WHERE kind='settings' AND id='global';
INSERT OR IGNORE INTO version_info(revision,previous_revision,origin,actor,message,dependencies)
 SELECT revision,(SELECT max(revision) FROM profile_history WHERE profile_id=h.profile_id AND revision<h.revision),
 'System','migration','升级前配置',CASE WHEN revision=(SELECT max(revision) FROM profile_history WHERE profile_id=h.profile_id)
 THEN coalesce(json_extract(data,'$.pinned'),(SELECT deps FROM studio_dependencies)) END FROM profile_history h;
CREATE TRIGGER IF NOT EXISTS capture_version AFTER INSERT ON profile_history BEGIN
 INSERT INTO version_info(revision,previous_revision,origin,actor,message,dependencies)
 VALUES(NEW.revision,(SELECT max(revision) FROM profile_history WHERE profile_id=NEW.profile_id AND revision<NEW.revision),
 'Web','admin','保存订阅',coalesce(json_extract(NEW.data,'$.pinned'),(SELECT deps FROM studio_dependencies)));
END;
-- Refresh the previous 0.2.9 trigger transactionally. Editing a library
-- description cannot change execution and must not version every consumer.
DROP TRIGGER IF EXISTS version_settings;
CREATE TRIGGER version_settings AFTER UPDATE OF data ON records
WHEN NEW.kind='settings' AND NEW.id='global' BEGIN
 INSERT INTO profile_history(profile_id,saved_at,data)
 SELECT id,strftime('%Y-%m-%dT%H:%M:%fZ','now'),json_remove(data,'$.subscription_token') FROM records WHERE kind='profile' AND json_extract(data,'$.pinned') IS NULL AND (
 (SELECT json_group_array(json_array(json_extract(value,'$.name'),json_extract(value,'$.code'))) FROM json_each(NEW.data,'$.script_tools') WHERE type='object')
 IS NOT (SELECT json_group_array(json_array(json_extract(value,'$.name'),json_extract(value,'$.code'))) FROM json_each(OLD.data,'$.script_tools') WHERE type='object') OR
 json_extract(NEW.data,'$.rule_lists') IS NOT json_extract(OLD.data,'$.rule_lists') OR
 (json_extract(data,'$.template_mode') IN ('reuse','merge') AND json_extract(NEW.data,'$.template') IS NOT json_extract(OLD.data,'$.template')));
END;
CREATE TABLE IF NOT EXISTS version_artifacts(
 revision INTEGER PRIMARY KEY REFERENCES profile_history(revision),
 delta TEXT NOT NULL, sealed_yaml BLOB
);
CREATE TRIGGER IF NOT EXISTS immutable_profile_history BEFORE UPDATE ON profile_history
BEGIN SELECT RAISE(ABORT,'IMMUTABLE_REVISION'); END;
CREATE TRIGGER IF NOT EXISTS immutable_version_info BEFORE UPDATE ON version_info
WHEN OLD.validation IS NOT NULL
BEGIN SELECT RAISE(ABORT,'IMMUTABLE_REVISION'); END;
-- IDs only; never duplicate a source URL. A URL or import-policy change
-- advances the binding. Ordinary cache refreshes leave it intact.
CREATE TABLE IF NOT EXISTS source_bindings(id TEXT PRIMARY KEY, generation INTEGER NOT NULL);
INSERT OR IGNORE INTO source_bindings SELECT id,1 FROM records WHERE kind='subscription';
CREATE TABLE IF NOT EXISTS version_sources(
 revision INTEGER REFERENCES profile_history(revision), id TEXT, generation INTEGER,
 PRIMARY KEY(revision,id)
);
INSERT OR IGNORE INTO version_sources
 SELECT h.revision,b.id,b.generation FROM profile_history h
 JOIN version_info v USING(revision) JOIN json_each(h.data,'$.subscription_ids') j
 JOIN source_bindings b ON b.id=j.value WHERE v.dependencies IS NOT NULL;
CREATE TRIGGER IF NOT EXISTS register_binding AFTER INSERT ON records WHEN NEW.kind='subscription'
BEGIN INSERT OR IGNORE INTO source_bindings VALUES(NEW.id,1); END;
CREATE TRIGGER IF NOT EXISTS snapshot_bindings AFTER INSERT ON profile_history BEGIN
 INSERT INTO version_sources SELECT NEW.revision,b.id,b.generation
 FROM json_each(NEW.data,'$.subscription_ids') j JOIN source_bindings b ON b.id=j.value;
END;
CREATE TRIGGER IF NOT EXISTS change_binding AFTER UPDATE OF data ON records
WHEN NEW.kind='subscription' AND (json_extract(OLD.data,'$.url') IS NOT json_extract(NEW.data,'$.url')
 OR coalesce(json_extract(OLD.data,'$.keep_proxy_groups'),0) != coalesce(json_extract(NEW.data,'$.keep_proxy_groups'),0))
BEGIN
 UPDATE source_bindings SET generation=generation+1 WHERE id=NEW.id;
 INSERT INTO profile_history(profile_id,saved_at,data)
 SELECT id,strftime('%Y-%m-%dT%H:%M:%fZ','now'),json_remove(data,'$.subscription_token')
 FROM records WHERE kind='profile' AND NEW.id IN (SELECT value FROM json_each(data,'$.subscription_ids'));
END;
