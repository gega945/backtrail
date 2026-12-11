CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT
);

CREATE TABLE paths (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL,
    name TEXT NOT NULL,
    raw BLOB NOT NULL DEFAULT x'',
    UNIQUE(path, raw)
);

CREATE TABLE file_events (
    id INTEGER PRIMARY KEY,
    ts INTEGER NOT NULL,
    op TEXT NOT NULL,
    path_id INTEGER NOT NULL REFERENCES paths(id),
    old_path_id INTEGER REFERENCES paths(id),
    is_dir INTEGER NOT NULL DEFAULT 0,
    count INTEGER
);
CREATE INDEX idx_fe_ts ON file_events(ts);
CREATE INDEX idx_fe_path ON file_events(path_id);
CREATE INDEX idx_fe_old ON file_events(old_path_id);
CREATE INDEX idx_fe_dirs ON file_events(ts)
    WHERE is_dir = 1 AND op IN ('move','move_in','move_out','trash','delete','moved_from','moved_to');

CREATE VIRTUAL TABLE paths_fts USING fts5(
    name, path,
    content='paths', content_rowid='id',
    tokenize='trigram'
);
CREATE TRIGGER paths_ai AFTER INSERT ON paths BEGIN
    INSERT INTO paths_fts(rowid, name, path) VALUES (new.id, new.name, new.path);
END;
CREATE TRIGGER paths_ad AFTER DELETE ON paths BEGIN
    INSERT INTO paths_fts(paths_fts, rowid, name, path) VALUES ('delete', old.id, old.name, old.path);
END;
CREATE TRIGGER paths_au AFTER UPDATE ON paths BEGIN
    INSERT INTO paths_fts(paths_fts, rowid, name, path) VALUES ('delete', old.id, old.name, old.path);
    INSERT INTO paths_fts(rowid, name, path) VALUES (new.id, new.name, new.path);
END;

CREATE TABLE apps (
    id INTEGER PRIMARY KEY,
    name TEXT,
    wm_class TEXT,
    exe TEXT,
    UNIQUE(wm_class, exe)
);

CREATE TABLE window_spans (
    id INTEGER PRIMARY KEY,
    start_ts INTEGER,
    end_ts INTEGER,
    app_id INTEGER REFERENCES apps(id),
    title TEXT,
    pid INTEGER
);
CREATE INDEX idx_ws_start ON window_spans(start_ts);

CREATE TABLE app_events (
    id INTEGER PRIMARY KEY,
    ts INTEGER,
    app_id INTEGER REFERENCES apps(id),
    kind TEXT
);

CREATE TABLE idle_spans (
    id INTEGER PRIMARY KEY,
    start_ts INTEGER,
    end_ts INTEGER
);

CREATE TABLE system_events (
    id INTEGER PRIMARY KEY,
    ts INTEGER,
    kind TEXT,
    detail TEXT
);

CREATE TABLE daemon_runs (
    id INTEGER PRIMARY KEY,
    start_ts INTEGER,
    end_ts INTEGER,
    last_alive_ts INTEGER,
    version TEXT
);

CREATE TABLE trash_map (
    id INTEGER PRIMARY KEY,
    ts INTEGER NOT NULL,
    trash_dir TEXT NOT NULL,
    trash_name TEXT NOT NULL,
    orig_path_id INTEGER NOT NULL REFERENCES paths(id)
);
CREATE INDEX idx_tm_lookup ON trash_map(trash_dir, trash_name, ts);
