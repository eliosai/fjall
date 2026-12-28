use fjall::{Database, KeyspaceCreateOptions};
use rand::{rngs::StdRng, RngExt, SeedableRng};
use std::{io::ErrorKind, path::Path};
use test_log::test;

fn journal_bytes(path: &Path) -> std::io::Result<u64> {
    let mut sum = 0;

    for entry in std::fs::read_dir(path)? {
        let entry = entry?;

        if entry.path().extension().is_some_and(|x| x == "jnl") {
            sum += match entry.metadata() {
                Ok(metadata) => metadata.len(),
                // A worker has just deleted it
                Err(e) if e.kind() == ErrorKind::NotFound => 0,
                Err(e) => return Err(e),
            };
        }
    }

    Ok(sum)
}

/// 8 KiB that do not compress
fn value(i: u32) -> Vec<u8> {
    let mut value = vec![0; 8 * 1_024];
    StdRng::seed_from_u64(i.into()).fill(&mut value[..]);
    value
}

/// With a small limit, all journals together stay below the size that one has by default.
#[test]
fn journals_stay_small() -> fjall::Result<()> {
    const LIMIT: u64 = 4 * 1_024 * 1_024;

    let folder = tempfile::tempdir()?;
    let builder = || Database::builder(folder.path()).max_journaling_size(LIMIT);
    let options = || KeyspaceCreateOptions::default().max_memtable_size(1_024 * 1_024);

    {
        let db = builder().open()?;
        let tree = db.keyspace("default", options)?;
        assert_eq!(LIMIT, journal_bytes(folder.path())?);

        // 32 MiB
        for i in 0..4_096_u32 {
            tree.insert(i.to_be_bytes(), value(i))?;
            assert!(journal_bytes(folder.path())? < 32 * 1_024 * 1_024);
        }

        assert!(!folder.path().join("0.jnl").try_exists()?);
    }

    let db = builder().open()?;
    let tree = db.keyspace("default", options)?;

    for i in 0..4_096_u32 {
        assert_eq!(Some(value(i).into()), tree.get(i.to_be_bytes())?);
    }

    Ok(())
}
