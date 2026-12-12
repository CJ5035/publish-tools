use super::TestEnvError;
use rusqlite::{Connection, TransactionBehavior};

const INITIAL_SCHEMA: &str = "
CREATE TABLE t_test_env_schema_version (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), version INTEGER NOT NULL
);
CREATE TABLE t_test_env_profile (
    id TEXT PRIMARY KEY NOT NULL, project_id INTEGER NOT NULL,
    environment INTEGER NOT NULL CHECK(environment IN (1,2,3,4)),
    name TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>=1),
    config_json TEXT NOT NULL, archived INTEGER NOT NULL DEFAULT 0 CHECK(archived IN (0,1))
);
CREATE TABLE t_test_env_connector (
    id TEXT PRIMARY KEY NOT NULL, kind TEXT NOT NULL, version INTEGER NOT NULL,
    transport TEXT NOT NULL, endpoint TEXT NOT NULL, credential_ref TEXT
);
INSERT INTO t_test_env_schema_version(singleton,version) VALUES(1,1);";

const RUN_SCHEMA: &str = "
CREATE TABLE t_test_env_run (
    id TEXT PRIMARY KEY NOT NULL, request_id TEXT NOT NULL UNIQUE, request_hash TEXT NOT NULL,
    profile_id TEXT NOT NULL, revision INTEGER NOT NULL, snapshot_json TEXT NOT NULL,
    status TEXT NOT NULL, stage TEXT NOT NULL, cancel_requested INTEGER NOT NULL DEFAULT 0,
    error_code TEXT, cleanup TEXT NOT NULL, created_utc TEXT NOT NULL, updated_utc TEXT NOT NULL
);
CREATE INDEX ix_test_env_profile_run ON t_test_env_run(profile_id,created_utc,id);
CREATE TABLE t_test_env_log (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT NOT NULL, stage TEXT NOT NULL,
    code TEXT NOT NULL, message TEXT NOT NULL, created_utc TEXT NOT NULL
);
CREATE INDEX ix_test_env_log_run ON t_test_env_log(run_id,seq);
CREATE TABLE t_test_env_mutation (
    id TEXT PRIMARY KEY NOT NULL, run_id TEXT NOT NULL, path_key TEXT NOT NULL,
    display_path TEXT NOT NULL, original_exists INTEGER NOT NULL, original_cipher BLOB,
    original_sha256 TEXT, expected_sha256 TEXT NOT NULL, original_mtime INTEGER, original_attrs INTEGER,
    parent_identity TEXT NOT NULL, file_identity TEXT,
    phase TEXT NOT NULL, decision_rev INTEGER NOT NULL DEFAULT 0,
    confirmed_identity TEXT, confirmed_hash TEXT, confirmed_utc TEXT, UNIQUE(run_id,path_key)
);";

const RESOURCE_SCHEMA: &str = "
ALTER TABLE t_test_env_run ADD COLUMN checks_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE t_test_env_run ADD COLUMN readiness TEXT;
ALTER TABLE t_test_env_run ADD COLUMN attention_code TEXT;
ALTER TABLE t_test_env_mutation ADD COLUMN expected_mtime INTEGER;
CREATE TABLE t_test_env_resource (
    id TEXT PRIMARY KEY NOT NULL, run_id TEXT NOT NULL, component TEXT NOT NULL,
    resource_key TEXT NOT NULL DEFAULT 'host', phase TEXT NOT NULL, vs_owner TEXT NOT NULL,
    host_owner TEXT NOT NULL, solution_path TEXT, project_path TEXT, endpoint TEXT,
    local_port INTEGER, vs_pid INTEGER, vs_created INTEGER, host_pid INTEGER,
    host_created INTEGER, intent_json TEXT NOT NULL, vs_fields_json TEXT NOT NULL DEFAULT '{}',
    updated_utc TEXT NOT NULL, UNIQUE(run_id,component,resource_key)
);";
const LIVE_VS_INDEX: &str =
    "CREATE UNIQUE INDEX ix_test_env_live_vs ON t_test_env_resource(vs_pid,vs_created)
     WHERE vs_pid IS NOT NULL AND vs_created IS NOT NULL AND phase NOT IN ('Released','Detached')";
const LIVE_PORT_INDEX: &str =
    "CREATE UNIQUE INDEX ix_test_env_live_port ON t_test_env_resource(local_port)
     WHERE local_port IS NOT NULL AND host_owner IN ('planned','created') AND phase NOT IN ('Released','Detached')";

const V1_COLUMNS: &[(&str, &str, &str)] = &[
    (
        "t_test_env_schema_version",
        "singleton,version",
        "singleton",
    ),
    (
        "t_test_env_profile",
        "id,project_id,environment,name,revision,config_json,archived",
        "id",
    ),
    (
        "t_test_env_connector",
        "id,kind,version,transport,endpoint,credential_ref",
        "id",
    ),
];

const V2_COLUMNS: &[(&str, &str, &str)] = &[
    ("t_test_env_run", "id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cancel_requested,error_code,cleanup,created_utc,updated_utc", "id"),
    ("t_test_env_log", "seq,run_id,stage,code,message,created_utc", "seq"),
    ("t_test_env_mutation", "id,run_id,path_key,display_path,original_exists,original_cipher,original_sha256,expected_sha256,original_mtime,original_attrs,parent_identity,file_identity,phase,decision_rev,confirmed_identity,confirmed_hash,confirmed_utc", "id"),
];
const V3_COLUMNS: &[(&str, &str, &str)] = &[
    ("t_test_env_run", "id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cancel_requested,error_code,cleanup,created_utc,updated_utc,checks_json,readiness,attention_code", "id"),
    ("t_test_env_log", "seq,run_id,stage,code,message,created_utc", "seq"),
    ("t_test_env_mutation", "id,run_id,path_key,display_path,original_exists,original_cipher,original_sha256,expected_sha256,original_mtime,original_attrs,parent_identity,file_identity,phase,decision_rev,confirmed_identity,confirmed_hash,confirmed_utc,expected_mtime", "id"),
    ("t_test_env_resource", "id,run_id,component,resource_key,phase,vs_owner,host_owner,solution_path,project_path,endpoint,local_port,vs_pid,vs_created,host_pid,host_created,intent_json,vs_fields_json,updated_utc", "id"),
];

pub(super) fn migrate(db: &mut Connection) -> Result<(), TestEnvError> {
    migrate_schema(db).map_err(|_| TestEnvError::unavailable())
}

fn migrate_schema(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version = schema_version(&tx)?;
    if version == 0 {
        tx.execute_batch(INITIAL_SCHEMA)?;
    }
    if version < 2 {
        tx.execute_batch(RUN_SCHEMA)?;
        if tx.execute(
            "UPDATE t_test_env_schema_version SET version=2 WHERE singleton=1 AND version=1",
            [],
        )? != 1
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
    }
    if version < 3 {
        validate_run_schema(&tx, 2)?;
        tx.execute_batch(RESOURCE_SCHEMA)?;
        tx.execute(LIVE_VS_INDEX, [])?;
        tx.execute(LIVE_PORT_INDEX, [])?;
        if tx.execute(
            "UPDATE t_test_env_schema_version SET version=3 WHERE singleton=1 AND version=2",
            [],
        )? != 1
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
    }
    validate_current(&tx)?;
    tx.commit()
}

pub(crate) fn allows_workspace_bootstrap(db: &Connection) -> rusqlite::Result<bool> {
    let extra_objects: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE lower(name) GLOB 'ix_test_env_*')",
        [],
        |row| row.get(0),
    )?;
    Ok(!extra_objects && schema_version(db)? < 2)
}

fn schema_version(db: &Connection) -> rusqlite::Result<i64> {
    let (objects, tables): (usize, usize) = db.query_row(
        "SELECT count(*), count(CASE WHEN type='table' THEN 1 END)
         FROM sqlite_master WHERE lower(name) GLOB 't_test_env_*'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if objects == 0 {
        return Ok(0);
    }
    if objects != tables {
        return Err(rusqlite::Error::InvalidQuery);
    }
    for &(table, columns, primary_key) in V1_COLUMNS {
        verify_table(db, table, columns, primary_key)?;
    }
    let version: i64 = db.query_row(
        "SELECT version FROM t_test_env_schema_version WHERE singleton=1
         AND (SELECT count(*) FROM t_test_env_schema_version)=1",
        [],
        |row| row.get(0),
    )?;
    match (version, tables) {
        (1, 3) | (2, 6) | (3, 7) => Ok(version),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(super) fn validate_current(db: &Connection) -> rusqlite::Result<()> {
    validate_run_schema(db, 3)?;
    verify_index(
        db,
        "t_test_env_resource",
        None,
        "run_id,component,resource_key",
        true,
    )?;
    verify_partial_index(
        db,
        "ix_test_env_live_vs",
        "vs_pid,vs_created",
        LIVE_VS_INDEX,
    )?;
    verify_partial_index(db, "ix_test_env_live_port", "local_port", LIVE_PORT_INDEX)
}

fn validate_run_schema(db: &Connection, version: i64) -> rusqlite::Result<()> {
    if schema_version(db)? != version {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let layout = if version == 2 { V2_COLUMNS } else { V3_COLUMNS };
    for &(table, columns, primary_key) in layout {
        verify_table(db, table, columns, primary_key)?;
    }
    verify_index(db, "t_test_env_run", None, "request_id", true)?;
    verify_index(
        db,
        "t_test_env_run",
        Some("ix_test_env_profile_run"),
        "profile_id,created_utc,id",
        false,
    )?;
    verify_index(
        db,
        "t_test_env_log",
        Some("ix_test_env_log_run"),
        "run_id,seq",
        false,
    )?;
    verify_index(db, "t_test_env_mutation", None, "run_id,path_key", true)
}

fn verify_table(
    db: &Connection,
    table: &str,
    columns: &str,
    primary_key: &str,
) -> rusqlite::Result<()> {
    let valid: bool = db.query_row(
        "SELECT
          (SELECT group_concat(name) FROM (SELECT name FROM pragma_table_info(?1) ORDER BY cid))=?2
          AND (SELECT group_concat(name) FROM (SELECT name FROM pragma_table_info(?1) WHERE pk>0 ORDER BY pk))=?3",
        (table, columns, primary_key), |row| Ok(row.get::<_, Option<bool>>(0)?.unwrap_or(false)),
    )?;
    if !valid {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let mut statement =
        db.prepare("SELECT name,type,[notnull],dflt_value FROM pragma_table_info(?1)")?;
    let mut rows = statement.query([table])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let kind = match name.as_str() {
            "singleton" | "version" | "project_id" | "environment" | "revision" | "archived"
            | "cancel_requested" | "seq" | "original_exists" | "original_mtime"
            | "original_attrs" | "decision_rev" | "expected_mtime" | "local_port" | "vs_pid"
            | "vs_created" | "host_pid" | "host_created" => "INTEGER",
            "original_cipher" => "BLOB",
            _ => "TEXT",
        };
        let nullable = matches!(
            name.as_str(),
            "singleton"
                | "seq"
                | "credential_ref"
                | "error_code"
                | "original_cipher"
                | "original_sha256"
                | "original_mtime"
                | "original_attrs"
                | "file_identity"
                | "confirmed_identity"
                | "confirmed_hash"
                | "confirmed_utc"
                | "readiness"
                | "attention_code"
                | "expected_mtime"
                | "solution_path"
                | "project_path"
                | "local_port"
                | "vs_pid"
                | "vs_created"
                | "host_pid"
                | "host_created"
        ) || (table == "t_test_env_resource" && name == "endpoint");
        let default = match name.as_str() {
            "archived" | "cancel_requested" | "decision_rev" => Some("0"),
            "checks_json" => Some("'[]'"),
            "resource_key" => Some("'host'"),
            "vs_fields_json" => Some("'{}'"),
            _ => None,
        };
        if !row.get::<_, String>(1)?.eq_ignore_ascii_case(kind)
            || row.get::<_, bool>(2)? == nullable
            || row.get::<_, Option<String>>(3)?.as_deref() != default
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
    }
    Ok(())
}

fn verify_index(
    db: &Connection,
    table: &str,
    index: Option<&str>,
    columns: &str,
    unique: bool,
) -> rusqlite::Result<()> {
    let valid: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_index_list(?1) i
         WHERE (?2 IS NULL OR i.name=?2) AND i.[unique]=?4 AND i.partial=0
         AND (SELECT group_concat(coalesce(name,'')) FROM (SELECT name FROM pragma_index_info(i.name) ORDER BY seqno))=?3)",
        (table, index, columns, unique), |row| row.get(0),
    )?;
    valid.then_some(()).ok_or(rusqlite::Error::InvalidQuery)
}

fn verify_partial_index(
    db: &Connection,
    name: &str,
    columns: &str,
    definition: &str,
) -> rusqlite::Result<()> {
    let valid: bool = db.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM pragma_index_list('t_test_env_resource') i
           JOIN sqlite_schema s ON s.name=i.name AND s.type='index'
           WHERE i.name=?1 AND i.[unique]=1 AND i.partial=1 AND s.sql=?3
           AND (SELECT group_concat(coalesce(name,'')) FROM
                (SELECT name FROM pragma_index_info(i.name) ORDER BY seqno))=?2)",
        (name, columns, definition),
        |row| row.get(0),
    )?;
    valid.then_some(()).ok_or(rusqlite::Error::InvalidQuery)
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    #[test]
    fn phase3_schema_preserves_v2_and_checks_partial_index_predicate() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(super::INITIAL_SCHEMA).unwrap();
        db.execute_batch(super::RUN_SCHEMA).unwrap();
        db.execute_batch(
            "UPDATE t_test_env_schema_version SET version=2;
             INSERT INTO t_test_env_run VALUES('legacy','req','hash','profile',2,
                 '{\"components\":[\"WebApiHost\"],\"credentialRefs\":[\"connector-v2\"]}',
                 'NeedsAttention','Restore',0,'BuildFailed','Pending','t','t');
             INSERT INTO t_test_env_mutation
                 (id,run_id,path_key,display_path,original_exists,expected_sha256,parent_identity,phase)
                 VALUES('file','legacy','key','path',0,'hash','parent','Applied');
             CREATE TABLE unrelated(id TEXT);
             CREATE INDEX ix_test_env_live_vs ON unrelated(id);",
        )
        .unwrap();
        assert_eq!(
            super::migrate(&mut db).unwrap_err().code,
            "ModuleUnavailable"
        );
        assert_eq!(super::schema_version(&db).unwrap(), 2);
        assert!(db
            .prepare("SELECT checks_json FROM t_test_env_run")
            .is_err());

        db.execute("DROP INDEX ix_test_env_live_vs", []).unwrap();
        for _ in 0..2 {
            super::migrate(&mut db).unwrap();
            assert_eq!(super::schema_version(&db).unwrap(), 3);
            let record: (String, String, Option<i64>) = db
                .query_row(
                    "SELECT r.error_code,r.checks_json,m.expected_mtime FROM t_test_env_run r
                 JOIN t_test_env_mutation m ON m.run_id=r.id WHERE r.id='legacy'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            assert_eq!(record, ("BuildFailed".into(), "[]".into(), None));
            assert!(super::super::config_profile::committed_references(&db)
                .unwrap()
                .contains("connector-v2"));
        }
        db.execute_batch(
            "DROP INDEX ix_test_env_live_vs;
             CREATE UNIQUE INDEX ix_test_env_live_vs ON t_test_env_resource(vs_pid,vs_created)
              WHERE 0;",
        )
        .unwrap();
        assert_eq!(
            super::migrate(&mut db).unwrap_err().code,
            "ModuleUnavailable"
        );
        assert!(super::super::config_profile::committed_references(&db).is_err());
    }

    #[test]
    fn phase1_schema() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER PRIMARY KEY, name TEXT);
             INSERT INTO t_project VALUES(7,'升级前项目');
             CREATE TABLE t_publish_job(id TEXT PRIMARY KEY, state TEXT NOT NULL);
             INSERT INTO t_publish_job VALUES('previous','completed');",
        )
        .unwrap();
        super::migrate(&mut db).unwrap();
        super::migrate(&mut db).unwrap();
        let row: (i64, String) = db
            .query_row(
                "SELECT v.version, p.name FROM t_test_env_schema_version v, t_project p
                 WHERE v.singleton=1 AND p.id=7",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, (3, String::from("升级前项目")));
        assert_eq!(
            db.query_row("SELECT id,state FROM t_publish_job", [], |row| Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?
            )))
            .unwrap(),
            ("previous".into(), "completed".into())
        );
    }

    #[test]
    fn phase1_schema_empty_and_newer() {
        let mut db = Connection::open_in_memory().unwrap();
        super::migrate(&mut db).unwrap();
        let count: i64 = db
            .query_row("SELECT count(*) FROM t_test_env_profile", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
        db.execute("UPDATE t_test_env_schema_version SET version=4", [])
            .unwrap();
        assert_eq!(
            super::migrate(&mut db).unwrap_err().code,
            "ModuleUnavailable"
        );
        let version: i64 = db
            .query_row("SELECT version FROM t_test_env_schema_version", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, 4);
    }

    #[test]
    fn phase1_schema_incomplete() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute("CREATE TABLE t_test_env_profile (id TEXT)", [])
            .unwrap();
        assert_eq!(
            super::migrate(&mut db).unwrap_err().code,
            "ModuleUnavailable"
        );
        assert!(db
            .prepare("SELECT version FROM t_test_env_schema_version")
            .is_err());
        db.execute("DROP TABLE t_test_env_profile", []).unwrap();
        super::migrate(&mut db).unwrap();
        db.execute("ALTER TABLE t_test_env_connector DROP COLUMN transport", [])
            .unwrap();
        assert_eq!(
            super::migrate(&mut db).unwrap_err().code,
            "ModuleUnavailable"
        );
    }

    #[test]
    fn phase2_schema_preserves_all_v1_fields_and_rolls_back_failed_upgrade() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(super::INITIAL_SCHEMA).unwrap();
        db.execute_batch("INSERT INTO t_test_env_profile VALUES('p',7,2,'旧配置',7,'{}',1);
            INSERT INTO t_test_env_connector VALUES('c','Gateway',3,'Http','https://example.invalid','credential/v3');
            CREATE TABLE unrelated(id TEXT);
            CREATE INDEX ix_test_env_log_run ON unrelated(id);").unwrap();
        assert!(super::migrate(&mut db).is_err());
        assert_eq!(super::schema_version(&db).unwrap(), 1);
        db.execute("DROP INDEX ix_test_env_log_run", []).unwrap();
        assert!(super::allows_workspace_bootstrap(&db).unwrap());
        for _ in 0..2 {
            super::migrate(&mut db).unwrap();
            let profile = db
                .query_row("SELECT * FROM t_test_env_profile", [], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, i64>(6)?,
                    ))
                })
                .unwrap();
            assert_eq!(
                profile,
                ("p".into(), 7, 2, "旧配置".into(), 7, "{}".into(), 1)
            );
            let connector = db
                .query_row("SELECT * FROM t_test_env_connector", [], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                })
                .unwrap();
            assert_eq!(
                connector,
                (
                    "c".into(),
                    "Gateway".into(),
                    3,
                    "Http".into(),
                    "https://example.invalid".into(),
                    "credential/v3".into()
                )
            );
        }
        assert!(!super::allows_workspace_bootstrap(&db).unwrap());
        db.execute("DROP INDEX ix_test_env_log_run", []).unwrap();
        assert!(super::migrate(&mut db).is_err());
    }
}
