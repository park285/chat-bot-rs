use std::fmt::Write;
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use sqlitedb::rusqlite::{Connection, OpenFlags};
use templates::{Bundle, Entry, Key, Scope};
use templates_sqlite::Error;

const ACTIVE: &str = include_str!("active.sql");

fn clean(path: &Path) -> Result<bool, Error> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut other = path.as_os_str().to_owned();
        other.push(suffix);
        match std::fs::symlink_metadata(other) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

fn connect(path: &Path, lock: &File) -> Result<Connection, Error> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    lock.try_lock_shared().map_err(std::io::Error::from)?;
    if !clean(path)? {
        return Err(Error::File(std::io::Error::other(
            "template recovery required before offline inspection",
        )));
    }
    let db = {
        let mut uri = String::from("file:");
        for &byte in path.as_os_str().as_encoded_bytes() {
            if byte == b'/' {
                uri.push('/');
            } else {
                write!(uri, "%{byte:02X}").expect("write to a string");
            }
        }
        uri.push_str("?mode=ro&immutable=1");
        Connection::open_with_flags(uri, flags | OpenFlags::SQLITE_OPEN_URI)?
    };
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "PRAGMA query_only = 1; PRAGMA temp_store = memory; PRAGMA foreign_keys = 1;",
    )?;
    Ok(db)
}

pub(super) fn active(path: &Path) -> Result<(i64, Bundle), Error> {
    let path = sqlitedb::DbPath::try_from(path)?;
    let path = path.as_path();
    let parent = path.parent().ok_or(Error::NotFound)?.symlink_metadata()?;
    if !parent.is_dir() || parent.mode() & 0o777 != 0o700 {
        return Err(Error::SnapshotFile);
    }
    let lock_path = path.with_added_extension("lock");
    for item in [path, &lock_path] {
        let info = item.symlink_metadata()?;
        if !info.is_file()
            || info.uid() != parent.uid()
            || info.mode() & 0o600 != 0o600
            || info.nlink() != 1
        {
            return Err(Error::SnapshotFile);
        }
    }
    let lock = File::open(lock_path)?;
    let db = connect(path, &lock)?;
    let active = load(&db, None)?;
    if active.0 > 1 {
        let (_, initial) = load(&db, Some(1))?;
        super::bot::summary_notices(&initial).map_err(|_| Error::InvalidSnapshot)?;
    }
    Ok(active)
}

fn load(db: &Connection, generation: Option<i64>) -> Result<(i64, Bundle), Error> {
    let mut statement = db.prepare(ACTIVE)?;
    let mut rows = statement.query([generation])?;
    let mut row = rows.next()?.ok_or(Error::NotFound)?;
    let generation = row.get::<_, i64>(0)?;
    if generation <= 0 {
        return Err(Error::InvalidSnapshot);
    }
    let mut bundle = Bundle {
        id: row.get(1)?,
        contract_id: row.get(2)?,
        defaults_ref: row.get(3)?,
        entries: Vec::new(),
    };
    loop {
        let scope = match row
            .get_ref(7)?
            .as_str()
            .map_err(|_| Error::InvalidSnapshot)?
        {
            "base" => Scope::Base,
            "global" => Scope::Global,
            "room" => Scope::Room(row.get(8)?),
            "channel" => Scope::Channel(row.get(8)?),
            _ => return Err(Error::InvalidSnapshot),
        };
        bundle.entries.push(Entry {
            key: Key {
                name: row.get(4)?,
                locale: row.get(5)?,
                variant: row.get(6)?,
            },
            scope,
            body: row.get(9)?,
        });
        let Some(next) = rows.next()? else { break };
        row = next;
    }
    Ok((generation, bundle))
}
