use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use sqlitedb::rusqlite::{Connection, OpenFlags};

use super::{MIGRATIONS, Origin, UNCONVERTED_DRAWS, has_unconverted_draws, open, query_origin};

const CHECK: &str = include_str!("queries/check_restored_state.sql");

struct Snapshot {
    origin: Origin,
    migrations: usize,
    inbox: i64,
}

fn inspect(db: &Connection) -> Result<Snapshot, &'static str> {
    if has_unconverted_draws(db).map_err(|_| "could not check restored state")? {
        return Err(UNCONVERTED_DRAWS);
    }
    let origin = query_origin(db).map_err(|_| "missing or invalid state origin")?;
    let (migrations, inbox, active, intact): (i64, i64, bool, bool) = db
        .query_row(CHECK, [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .map_err(|_| "could not check restored state")?;
    if active {
        return Err("inbox has pending or processing work");
    }
    if !intact {
        return Err("database integrity or foreign keys failed");
    }
    Ok(Snapshot {
        origin,
        migrations: usize::try_from(migrations).map_err(|_| "invalid migration count")?,
        inbox,
    })
}

fn standalone(path: &Path) -> io::Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        if Path::new(&side).try_exists()? {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    Ok(meta)
}

fn restore(backup: &Path, directory: &Path, target: &Path) -> io::Result<()> {
    let before = standalone(backup)?;
    let mut input = File::open(backup)?;
    let opened = input.metadata()?;
    if (before.dev(), before.ino()) != (opened.dev(), opened.ino()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    fs::DirBuilder::new().mode(0o700).create(directory)?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(target)?;
    let copied = io::copy(&mut input, &mut output)?;
    output.sync_all()?;
    let after = standalone(backup)?;
    if copied != before.len()
        || copied != after.len()
        || before.modified()? != after.modified()?
        || (
            opened.dev(),
            opened.ino(),
            opened.ctime(),
            opened.ctime_nsec(),
        ) != (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn prepare(backup: &Path, directory: &Path) -> Result<(PathBuf, Snapshot), &'static str> {
    let target = directory.join("chatbotrs-state.db");
    sqlitedb::DbPath::try_from(target.as_path())
        .map_err(|_| "expected an absolute work directory without parent traversal")?;
    restore(backup, directory, &target)
        .map_err(|_| "expected a standalone backup and a new private work directory")?;
    let db = Connection::open_with_flags(&target, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "could not open restored state")?;
    let before = inspect(&db)?;
    Ok((target, before))
}

async fn verify(path: PathBuf, before: &Snapshot) -> Result<(), &'static str> {
    let db = open(path)
        .await
        .map_err(|_| "state migration or reopening failed")?;
    let check = db
        .read(|connection| Ok::<_, sqlitedb::Error>(inspect(connection)))
        .await;
    db.close()
        .await
        .map_err(|_| "could not close restored state")?;
    let after = check.map_err(|_| "could not examine restored state")??;
    if before.origin != after.origin
        || before.inbox != after.inbox
        || after.migrations != MIGRATIONS.len()
    {
        return Err("origin, inbox size or migration count changed unexpectedly");
    }
    Ok(())
}

pub async fn rehearse(
    backup: PathBuf,
    directory: PathBuf,
    expected: usize,
) -> Result<(usize, usize), &'static str> {
    let (target, before) = tokio::task::spawn_blocking(move || prepare(&backup, &directory))
        .await
        .map_err(|_| "state restore interrupted")??;
    if before.migrations != expected {
        return Err("unexpected starting migration count");
    }
    verify(target.clone(), &before).await?;
    verify(target, &before).await?;
    Ok((before.migrations, MIGRATIONS.len()))
}
