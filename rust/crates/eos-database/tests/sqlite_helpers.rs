//! The SQLite helpers of `src/sqlite3.rs` refuse what `sqlite3` refuses: a row with
//! too few or too many bindings, SQL with more than one statement, SQL with a NUL.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use eos_database::sqlite3::{Connection, Param, SqlValue};

/// A fresh database file below the target folder of the tests.
fn database_file(name: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("eos-sqlite-{}-{n}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).ok();
    folder.join("data.db")
}

fn connect(path: &Path) -> Connection {
    use std::os::unix::ffi::OsStrExt;
    Connection::connect(path.as_os_str().as_bytes()).expect("a connection")
}

fn rows(connection: &mut Connection) -> Vec<Vec<SqlValue>> {
    connection
        .execute("SELECT a, b FROM t ORDER BY rowid", &[])
        .expect("a select")
}

#[test]
fn a_row_with_a_wrong_number_of_bindings_is_refused() {
    let path = database_file("bindings");
    let mut connection = connect(&path);
    connection
        .execute("CREATE TABLE t (a TEXT, b TEXT)", &[])
        .expect("a table");
    let error = connection
        .executemany(
            "INSERT INTO t VALUES (?, ?)",
            &[
                vec![Param::Text("x"), Param::Text("y")],
                vec![Param::Text("z")],
            ],
        )
        .expect_err("a row of one value");
    assert_eq!(error.class_name, "ProgrammingError");
    assert_eq!(
        error.message,
        "Incorrect number of bindings supplied. The current statement uses 2, and there \
         are 1 supplied."
    );
    // The first row stays, the second is not stored with the first row's value.
    assert_eq!(
        rows(&mut connection),
        vec![vec![SqlValue::Text("x".into()), SqlValue::Text("y".into())]]
    );
    let error = connection
        .execute(
            "INSERT INTO t VALUES (?, ?)",
            &[Param::Text("1"), Param::Text("2"), Param::Text("3")],
        )
        .expect_err("three values");
    assert_eq!(error.class_name, "ProgrammingError");
    assert!(error.message.contains("uses 2, and there are 3 supplied"));
    assert_eq!(rows(&mut connection).len(), 1);
}

#[test]
fn several_statements_or_a_nul_are_refused_before_anything_runs() {
    let path = database_file("statements");
    let mut connection = connect(&path);
    connection
        .execute(
            "CREATE TABLE t (a TEXT, b TEXT) -- trailing comment\n /* and more */ ",
            &[],
        )
        .expect("one statement with comments after it");
    let error = connection
        .execute(
            "INSERT INTO t VALUES ('a', 'b'); INSERT INTO t VALUES ('c', 'd')",
            &[],
        )
        .expect_err("two statements");
    assert_eq!(error.class_name, "ProgrammingError");
    assert_eq!(
        error.message,
        "You can only execute one statement at a time."
    );
    let error = connection
        .execute(
            "INSERT INTO t VALUES ('a', 'b'); SELECT * FROM missing",
            &[],
        )
        .expect_err("invalid second statement");
    assert_eq!(error.class_name, "ProgrammingError");
    let error = connection
        .execute("INSERT INTO t VALUES ('a', 'b')\0; DROP TABLE t", &[])
        .expect_err("a NUL");
    assert_eq!(error.class_name, "ProgrammingError");
    assert_eq!(error.message, "the query contains a null character");
    assert!(rows(&mut connection).is_empty());
}

/// The busy timeout of 5 seconds (`sqlite3.connect`'s default): a write waits while a
/// second connection holds `BEGIN IMMEDIATE`, and succeeds once it is released; a
/// transaction whose body fails is rolled back.
#[test]
fn a_write_waits_for_a_held_lock_and_a_failed_body_rolls_back() {
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, Instant};

    const HOLD: Duration = Duration::from_millis(400);
    let path = database_file("busy");
    connect(&path)
        .execute("CREATE TABLE t (a TEXT, b TEXT)", &[])
        .expect("a table");
    let locked = Arc::new(Barrier::new(2));
    let holder = {
        let (path, locked) = (path.clone(), locked.clone());
        std::thread::spawn(move || {
            let mut connection = connect(&path);
            connection
                .execute("BEGIN IMMEDIATE", &[])
                .expect("the lock");
            connection
                .execute("INSERT INTO t VALUES ('held', '1')", &[])
                .expect("a row");
            locked.wait();
            std::thread::sleep(HOLD);
            connection.commit().expect("a commit");
        })
    };
    locked.wait();
    let mut connection = connect(&path);
    let started = Instant::now();
    let saved = connection.transaction(|conn| {
        conn.execute("BEGIN IMMEDIATE", &[])?;
        conn.executemany(
            "INSERT INTO t VALUES (?, ?)",
            &[vec![Param::Text("waited"), Param::Text("2")]],
        )
    });
    let waited = started.elapsed();
    holder.join().expect("the holder ends");
    assert_eq!(saved.expect("the write after the wait"), 1);
    assert!(waited >= HOLD / 2, "the write did not wait: {waited:?}");
    assert!(
        waited < Duration::from_secs(5),
        "the write waited too long: {waited:?}"
    );

    let failed = connection.transaction(|conn| {
        conn.execute("BEGIN IMMEDIATE", &[])?;
        conn.execute("INSERT INTO t VALUES ('lost', '3')", &[])?;
        Err::<(), _>(eos_database::error::DbError::value("the body fails"))
    });
    assert_eq!(
        failed.expect_err("the body's error").message,
        "the body fails"
    );
    assert!(!connection.in_transaction());
    assert_eq!(
        rows(&mut connection),
        vec![
            vec![SqlValue::Text("held".into()), SqlValue::Text("1".into())],
            vec![SqlValue::Text("waited".into()), SqlValue::Text("2".into())],
        ]
    );
}

#[test]
fn cached_statements_rebind_every_value_after_a_constraint_error() {
    let mut db = Connection::connect(b":memory:").unwrap();
    db.execute("CREATE TABLE t (a TEXT PRIMARY KEY, b BLOB)", &[])
        .unwrap();
    let sql = "INSERT INTO t VALUES (?, ?)";
    db.execute(sql, &[Param::Text("a"), Param::Blob(&[0, 1])])
        .unwrap();
    let error = db
        .execute(sql, &[Param::Text("a"), Param::Blob(&[2])])
        .unwrap_err();
    assert_eq!(error.class_name, "IntegrityError");
    assert_eq!(error.message, "UNIQUE constraint failed: t.a");
    db.execute(sql, &[Param::Text("b\0c"), Param::Blob(&[])])
        .unwrap();
    assert_eq!(
        rows(&mut db),
        [
            vec![SqlValue::Text("a".into()), SqlValue::Blob(vec![0, 1])],
            vec![SqlValue::Text("b\0c".into()), SqlValue::Blob(vec![])],
        ]
    );
}

#[test]
fn failed_record_batch_restores_prior_values_and_releases_the_write_lock() {
    use eos_database::backend::{BackendConfig, DatabaseBackend};
    use eos_database::sqlitedb::SqliteDatabase;

    let folder = database_file("batch").with_file_name("data");
    let mut db = SqliteDatabase::new(BackendConfig {
        data_folder_path: folder,
        compression_level: 0,
    });
    db.open(None).unwrap();
    let original = [(vec![1], vec![42])];
    db.save_records(&original, None).unwrap();
    let mut observer = connect(&db.storage_path().join("data.db"));
    observer
        .execute(
            "CREATE TRIGGER reject_second BEFORE INSERT ON records WHEN NEW.key = x'02'
             BEGIN SELECT RAISE(FAIL, 'second row rejected'); END",
            &[],
        )
        .unwrap();
    let batch = [(vec![1], vec![0]), (vec![2], vec![1])];
    let error = db.save_records(&batch, None).unwrap_err();
    assert_eq!(error.class_name, "IntegrityError");
    assert_eq!(error.message, "second row rejected");
    assert_eq!(
        db.iterate_records(None, None, None, false).unwrap(),
        original
    );
    observer.execute("DROP TRIGGER reject_second", &[]).unwrap();
    assert_eq!(db.save_records(&batch, None).unwrap(), 2);
    assert_eq!(db.iterate_records(None, None, None, false).unwrap(), batch);
}
