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

pub(super) fn migrate(db: &mut Connection) -> Result<(), TestEnvError> {
    migrate_schema(db).map_err(|_| TestEnvError::unavailable())
}

fn migrate_schema(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (objects, tables): (i64, i64) = tx.query_row(
        "SELECT count(*), count(CASE WHEN type = 'table' THEN 1 END)
         FROM sqlite_master WHERE name COLLATE NOCASE IN
            ('t_test_env_schema_version','t_test_env_profile','t_test_env_connector')",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if objects == 0 {
        tx.execute_batch(INITIAL_SCHEMA)?;
    } else {
        if objects != 3 || tables != 3 {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let version: i64 = tx.query_row(
            "SELECT version FROM t_test_env_schema_version WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        if version != 1 {
            return Err(rusqlite::Error::InvalidQuery);
        }
        for columns in [
            "SELECT id, project_id, environment, name, revision, config_json, archived
             FROM t_test_env_profile LIMIT 0",
            "SELECT id, kind, version, transport, endpoint, credential_ref
             FROM t_test_env_connector LIMIT 0",
        ] {
            tx.prepare(columns)?.query([])?.next()?;
        }
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    #[test]
    fn phase1_schema() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER PRIMARY KEY, name TEXT);
             INSERT INTO t_project VALUES(7,'升级前项目');",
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
        assert_eq!(row, (1, String::from("升级前项目")));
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
        db.execute("UPDATE t_test_env_schema_version SET version=2", [])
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
        assert_eq!(version, 2);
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
}
