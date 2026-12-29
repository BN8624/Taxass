//! [APP-D06] 저장 자료를 SQLite 파일 하나(`taxass.sqlite3`)에 모은다. 급여(`payroll::filing::Store`)와
//! 카드매출(`cardsales::archive::Archive`)은 이 파일을 각자 열어 자기 표를 쓰고, 작은 설정은 `settings` 표에
//! 문서째로 둔다(`Doc`). 표 이름은 두 저장소가 겹치지 않아야 한다.
//!
//! 처음 켤 때 예전 파일을 옆 파일(`.new`)에 옮기고 내용이 같은지 확인한 뒤에만 이름을 바꾼다. 예전 파일은 고치지도
//! 지우지도 않는다. 화면이 뜨기 전에 죽어 예전 버전으로 되돌아가면([APP-D05]) 그 뒤의 작업이 예전 파일에 쌓이므로,
//! `confirm`을 부르지 못한 파일은 다음에 켤 때 버리고 다시 옮긴다. 확인 표시가 아예 없는 파일은 망가진 것으로 보고
//! 멈춘다. `NEVER` 망가진 파일을 예전 자료로 덮지 않는다.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OptionalExtension, params};

type Result<T> = std::result::Result<T, String>;

const CONFIRMED: &str = "_confirmed";
const KEEP_BACKUPS: usize = 10;

static SHARED: RwLock<Option<PathBuf>> = RwLock::new(None);

/// 옮겨 올 예전 파일들. 문서는 후보 가운데 처음 있는 파일을 쓴다.
#[derive(Default)]
pub struct Sources {
    pub databases: Vec<PathBuf>,
    pub docs: Vec<(&'static str, Vec<PathBuf>)>,
}

/// 저장 파일을 준비한다. 실패하면 새 파일을 남기지 않는다. 창을 하나만 켜는 화면 프로세스에서만 부른다.
pub fn init(path: &Path, sources: &Sources) -> Result<()> {
    let ready = path.exists()
        && confirmed(path).map_err(|e| {
            format!(
                "저장 파일을 읽을 수 없습니다. 같은 폴더의 backup에 있는 최근 사본의 이름을 바꿔 되돌릴 수 있습니다.\n{}\n{e}",
                path.display()
            )
        })?;
    if !ready {
        build(path, sources)
            .map_err(|e| format!("저장 자료를 한 파일로 옮기지 못했습니다. 예전 자료는 그대로 있습니다.\n{e}"))?;
    }
    share(path);
    Ok(())
}

/// 화면 프로세스가 이미 준비한 파일을 쓴다(제로페이 작업 프로세스).
pub fn attach(path: &Path) -> Result<()> {
    if !path.exists() {
        return Err(format!("저장 파일이 없습니다({}).", path.display()));
    }
    share(path);
    Ok(())
}

fn share(path: &Path) {
    *SHARED.write().unwrap_or_else(|e| e.into_inner()) = Some(path.to_path_buf());
}

pub fn path() -> Result<PathBuf> {
    SHARED.read().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| "저장 파일이 준비되지 않았습니다.".into())
}

/// 화면이 제대로 떴다. 이제부터는 이 파일이 원본이다.
pub fn confirm() -> Result<()> {
    write(&open(&path()?)?, CONFIRMED, b"1")
}

fn confirmed(path: &Path) -> Result<bool> {
    match read(&open(path)?, CONFIRMED)?.as_deref() {
        Some(b"1") => Ok(true),
        Some(_) => Ok(false),
        None => Err("Taxass 저장 자료가 아니거나 비어 있습니다.".into()),
    }
}

fn db_error(e: rusqlite::Error) -> String {
    format!("저장 파일 오류: {e}")
}

fn open(path: &Path) -> Result<Connection> {
    let c = Connection::open(path).map_err(db_error)?;
    c.busy_timeout(std::time::Duration::from_secs(5)).map_err(db_error)?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS settings(name TEXT PRIMARY KEY,value NOT NULL)").map_err(db_error)?;
    Ok(c)
}

fn read(c: &Connection, name: &str) -> Result<Option<Vec<u8>>> {
    c.query_row("SELECT value FROM settings WHERE name=?1", [name], |r| match r.get_ref(0)? {
        ValueRef::Text(b) | ValueRef::Blob(b) => Ok(b.to_vec()),
        other => Err(rusqlite::Error::InvalidColumnType(0, "value".into(), other.data_type())),
    })
    .optional()
    .map_err(db_error)
}

fn write(c: &Connection, name: &str, bytes: &[u8]) -> Result<()> {
    let value = match std::str::from_utf8(bytes) {
        Ok(text) => Value::Text(text.into()),
        Err(_) => Value::Blob(bytes.into()),
    };
    c.execute(
        "INSERT INTO settings VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
        params![name, value],
    )
    .map_err(db_error)?;
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn discard(path: &Path) {
    for suffix in ["", "-journal"] {
        let _ = std::fs::remove_file(with_suffix(path, suffix));
    }
}

fn build(path: &Path, sources: &Sources) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("폴더를 만들 수 없습니다({}): {e}", dir.display()))?;
    }
    let new = with_suffix(path, ".new");
    discard(&new);
    let result = fill(&new, sources).and_then(|()| {
        std::fs::rename(&new, path).map_err(|e| format!("저장 파일을 만들 수 없습니다({}): {e}", path.display()))
    });
    if result.is_err() {
        discard(&new);
    }
    result
}

fn fill(new: &Path, sources: &Sources) -> Result<()> {
    let mut c = open(new)?;
    for old in sources.databases.iter().filter(|p| p.exists()) {
        merge(&mut c, old).map_err(|e| format!("{}: {e}", old.display()))?;
    }
    for (name, candidates) in &sources.docs {
        let Some(old) = candidates.iter().find(|p| p.exists()) else { continue };
        let bytes = std::fs::read(old).map_err(|e| format!("{}: {e}", old.display()))?;
        write(&c, name, &bytes)?;
        if read(&c, name)?.as_deref() != Some(&bytes[..]) {
            return Err(format!("{}: 옮긴 내용이 다릅니다.", old.display()));
        }
    }
    write(&c, CONFIRMED, b"0")?;
    sound(&c)
}

fn sound(c: &Connection) -> Result<()> {
    let state: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(db_error)?;
    if state == "ok" { Ok(()) } else { Err(format!("저장 파일이 손상되었습니다: {state}")) }
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn schema(c: &Connection, kinds: &str) -> rusqlite::Result<Vec<(String, String)>> {
    c.prepare(&format!(
        "SELECT name,sql FROM old.sqlite_schema WHERE type IN ({kinds}) AND sql IS NOT NULL AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY rowid"
    ))?
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

/// 예전 데이터베이스의 표를 모양 그대로 만들고 내용을 옮긴다. 방아쇠는 내용을 옮긴 뒤에 만들어야 다시 돌지 않는다.
fn merge(c: &mut Connection, old: &Path) -> Result<()> {
    let name = old.to_str().ok_or("파일 경로를 읽을 수 없습니다.")?;
    c.execute_batch("PRAGMA foreign_keys=OFF").map_err(db_error)?;
    c.execute("ATTACH ?1 AS old", [name]).map_err(db_error)?;
    let tables = schema(c, "'table'").map_err(db_error)?;
    let tx = c.transaction().map_err(db_error)?;
    for (table, sql) in &tables {
        tx.execute_batch(sql).map_err(db_error)?;
        let q = quoted(table);
        let keyed: bool = tx
            .query_row("SELECT wr FROM pragma_table_list WHERE schema='old' AND name=?1", [table], |r| r.get(0))
            .map_err(db_error)?;
        // `history`와 `checks`는 같은 시각의 순서를 rowid로 가린다.
        let order = if keyed { "" } else { " ORDER BY rowid" };
        tx.execute_batch(&format!("INSERT INTO main.{q} SELECT * FROM old.{q}{order}")).map_err(db_error)?;
        let same: bool = tx
            .query_row(
                &format!(
                    "SELECT (SELECT COUNT(*) FROM main.{q})=(SELECT COUNT(*) FROM old.{q})
                       AND NOT EXISTS(SELECT * FROM main.{q} EXCEPT SELECT * FROM old.{q})
                       AND NOT EXISTS(SELECT * FROM old.{q} EXCEPT SELECT * FROM main.{q})"
                ),
                [],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        if !same {
            return Err(format!("옮긴 내용이 다릅니다({table})."));
        }
    }
    for (_, sql) in schema(&tx, "'index','trigger','view'").map_err(db_error)? {
        tx.execute_batch(&sql).map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    c.execute_batch("DETACH old").map_err(db_error)
}

/// 하루에 한 번 `backup` 폴더에 온전한 사본을 만들고 최근 것만 남긴다. 만들었으면 true.
/// 되돌릴 때는 Taxass를 끄고 사본을 `taxass.sqlite3`로 바꿔 둔다.
pub fn backup(today: &str) -> Result<bool> {
    backup_file(&path()?, today)
}

fn backup_file(path: &Path, today: &str) -> Result<bool> {
    let dir = path.parent().unwrap_or(Path::new(".")).join("backup");
    let copy = dir.join(format!("taxass-{today}.sqlite3"));
    if copy.exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("백업 폴더를 만들 수 없습니다: {e}"))?;
    let new = with_suffix(&copy, ".new");
    discard(&new);
    let made = (|| {
        let target = new.to_str().ok_or("백업 경로를 읽을 수 없습니다.")?;
        open(path)?.execute("VACUUM INTO ?1", [target]).map_err(db_error)?;
        let made = open(&new)?;
        write(&made, CONFIRMED, b"1")?;
        sound(&made)?;
        drop(made);
        std::fs::rename(&new, &copy).map_err(|e| format!("백업을 만들 수 없습니다: {e}"))
    })();
    if made.is_err() {
        discard(&new);
    }
    made?;
    let mut all: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| format!("백업 폴더를 읽을 수 없습니다: {e}"))?
        .filter_map(|f| Some(f.ok()?.path()))
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.len() == "taxass-0000-00-00.sqlite3".len() && n.starts_with("taxass-") && n.ends_with(".sqlite3")
            })
        })
        .collect();
    all.sort();
    for old in all.iter().rev().skip(KEEP_BACKUPS) {
        let _ = std::fs::remove_file(old);
    }
    Ok(true)
}

/// 문서 하나. 보통은 저장 파일의 `settings` 표에 있고, 밖에서 가져오거나 시험할 때는 따로 된 파일이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doc {
    Shared(&'static str),
    File(PathBuf),
}

impl Doc {
    pub fn read(&self) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Shared(name) => read(&open(&path()?)?, name),
            Self::File(path) => match std::fs::read(path) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("파일을 읽을 수 없습니다({}): {e}", path.display())),
            },
        }
    }

    pub fn read_text(&self) -> Result<Option<String>> {
        self.read()?
            .map(|b| String::from_utf8(b).map_err(|_| format!("저장된 내용이 글자가 아닙니다({self}).")))
            .transpose()
    }

    /// 파일이면 임시 파일에 다 쓴 뒤 바꿔 넣는다. 쓰는 도중에 멈춰도 원래 내용이 남는다.
    pub fn write(&self, bytes: &[u8]) -> Result<()> {
        let path = match self {
            Self::Shared(name) => return write(&open(&path()?)?, name, bytes),
            Self::File(path) => path,
        };
        let fail = |e: std::io::Error| format!("파일을 저장할 수 없습니다({}): {e}", path.display());
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let tmp = with_suffix(path, &format!(".{}.tmp", std::process::id()));
        let result = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result.map_err(fail)
    }
}

impl From<PathBuf> for Doc {
    fn from(path: PathBuf) -> Self {
        Self::File(path)
    }
}

impl From<&Path> for Doc {
    fn from(path: &Path) -> Self {
        Self::File(path.into())
    }
}

impl std::fmt::Display for Doc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Shared(name) => write!(f, "{name}"),
            Self::File(path) => write!(f, "{}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn old_files(dir: &Path) -> Sources {
        let (a, b) = (dir.join("a.sqlite3"), dir.join("b.sqlite3"));
        Connection::open(&a)
            .unwrap()
            .execute_batch(
                "CREATE TABLE office(code TEXT PRIMARY KEY,name TEXT);
                 CREATE TABLE history(code TEXT REFERENCES office(code),version INTEGER,at TEXT,PRIMARY KEY(code,version));
                 INSERT INTO office VALUES('001','가상상사');
                 INSERT INTO history VALUES('001',2,'같은 때'),('001',1,'같은 때');
                 CREATE TRIGGER no_edit BEFORE UPDATE ON history BEGIN SELECT RAISE(ABORT,'immutable'); END;",
            )
            .unwrap();
        Connection::open(&b)
            .unwrap()
            .execute_batch(
                "CREATE TABLE days(day TEXT PRIMARY KEY,records TEXT);
                 CREATE TABLE seen(day TEXT,PRIMARY KEY(day)) WITHOUT ROWID;
                 CREATE INDEX days_records ON days(records);
                 ALTER TABLE days ADD COLUMN late TEXT;
                 CREATE TRIGGER mark AFTER INSERT ON days BEGIN INSERT INTO seen VALUES(NEW.day); END;
                 INSERT INTO days VALUES('2026-01-01','[]',NULL);",
            )
            .unwrap();
        std::fs::write(dir.join("companies.json"), "{\"가\": 1}").unwrap();
        std::fs::write(dir.join("companies.dat"), [0xff, 0, 1]).unwrap();
        Sources {
            databases: vec![a, b, dir.join("없음.sqlite3")],
            docs: vec![
                ("companies", vec![dir.join("없음.json"), dir.join("companies.json")]),
                ("sealed", vec![dir.join("companies.dat")]),
                ("nothing", vec![dir.join("없음.json")]),
            ],
        }
    }

    fn one<T: rusqlite::types::FromSql>(c: &Connection, sql: &str) -> T {
        c.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn old_files_move_into_one_and_stay_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let sources = old_files(dir.path());
        let before: Vec<_> = sources.databases[..2].iter().map(|p| std::fs::read(p).unwrap()).collect();
        let path = dir.path().join("taxass.sqlite3");
        build(&path, &sources).unwrap();
        let c = open(&path).unwrap();
        assert_eq!(one::<String>(&c, "SELECT name FROM office"), "가상상사");
        assert_eq!(one::<i64>(&c, "SELECT version FROM history ORDER BY at DESC,rowid DESC"), 1);
        assert!(c.execute("UPDATE history SET version=9", []).is_err());
        assert_eq!(one::<i64>(&c, "SELECT COUNT(*) FROM seen"), 1);
        c.execute("INSERT INTO days VALUES('2026-01-02','[]','x')", []).unwrap();
        assert_eq!(one::<i64>(&c, "SELECT COUNT(*) FROM seen"), 2);
        assert_eq!(read(&c, "companies").unwrap().unwrap(), "{\"가\": 1}".as_bytes());
        assert_eq!(read(&c, "sealed").unwrap().unwrap(), [0xff, 0, 1]);
        assert_eq!(read(&c, "nothing").unwrap(), None);
        let after: Vec<_> = sources.databases[..2].iter().map(|p| std::fs::read(p).unwrap()).collect();
        assert!(before == after && !sources.databases[2].exists());
    }

    #[test]
    fn a_broken_old_file_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let sources = old_files(dir.path());
        std::fs::write(&sources.databases[1], "데이터베이스가 아님".repeat(100)).unwrap();
        let path = dir.path().join("taxass.sqlite3");
        assert!(build(&path, &sources).unwrap_err().contains("b.sqlite3"));
        assert!(!path.exists() && !dir.path().join("taxass.sqlite3.new").exists());
    }

    /// 공용 경로는 프로세스에 하나라 이 시험 하나에서만 쓴다.
    #[test]
    fn work_done_in_the_old_version_is_moved_again_until_the_window_showed() {
        let dir = tempfile::tempdir().unwrap();
        let sources = old_files(dir.path());
        let path = dir.path().join("새 폴더").join("taxass.sqlite3");
        let doc = Doc::Shared("companies");
        assert!(doc.read().is_err() && attach(&path).is_err());
        init(&path, &sources).unwrap();
        std::fs::write(dir.path().join("companies.json"), "되돌아간 버전에서 고침").unwrap();
        init(&path, &sources).unwrap();
        assert_eq!(doc.read_text().unwrap().unwrap(), "되돌아간 버전에서 고침");
        confirm().unwrap();
        doc.write("새 버전에서 고침".as_bytes()).unwrap();
        init(&path, &sources).unwrap();
        assert_eq!(doc.read_text().unwrap().unwrap(), "새 버전에서 고침");
        attach(&path).unwrap();
        assert_eq!(super::path().unwrap(), path);
        // 확인하기 전에 만든 사본으로 되돌려도 예전 파일로 덮지 않는다.
        write(&open(&path).unwrap(), CONFIRMED, b"0").unwrap();
        backup_file(&path, "2026-01-01").unwrap();
        std::fs::copy(path.with_file_name("backup").join("taxass-2026-01-01.sqlite3"), &path).unwrap();
        init(&path, &sources).unwrap();
        assert_eq!(doc.read_text().unwrap().unwrap(), "새 버전에서 고침");
        for broken in ["", "망가진 파일"] {
            std::fs::write(&path, broken.repeat(200)).unwrap();
            assert!(init(&path, &sources).unwrap_err().contains("backup"));
        }
    }

    #[test]
    fn one_backup_a_day_and_only_recent_ones_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("taxass.sqlite3");
        build(&path, &old_files(dir.path())).unwrap();
        let folder = dir.path().join("backup");
        for day in 1..=12 {
            assert!(backup_file(&path, &format!("2026-01-{day:02}")).unwrap());
        }
        std::fs::write(folder.join("내 메모.txt"), "x").unwrap();
        assert!(!backup_file(&path, "2026-01-12").unwrap());
        assert!(backup_file(&path, "2026-01-13").unwrap());
        let mut names: Vec<_> =
            std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names.len(), KEEP_BACKUPS + 1);
        assert_eq!((names[0].as_str(), names[10].as_str()), ("taxass-2026-01-04.sqlite3", "내 메모.txt"));
        assert_eq!(one::<String>(&open(&folder.join(&names[9])).unwrap(), "SELECT name FROM office"), "가상상사");
    }

    #[test]
    fn a_file_doc_is_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        let doc = Doc::File(dir.path().join("새").join("a.json"));
        assert_eq!(doc.read().unwrap(), None);
        doc.write(b"1").unwrap();
        doc.write(b"2").unwrap();
        assert_eq!(doc.read_text().unwrap().as_deref(), Some("2"));
        assert_eq!(std::fs::read_dir(dir.path().join("새")).unwrap().count(), 1);
        doc.write(&[0xff]).unwrap();
        assert!(doc.read_text().is_err());
    }
}
