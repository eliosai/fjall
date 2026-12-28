use fjall::{Database, Keyspace, KeyspaceCreateOptions, PersistMode};
use rand::{rngs::StdRng, RngExt, SeedableRng};
use std::{fs::File, io::Read, path::Path};
use test_log::test;

const BLOCK: usize = 4_096;

fn open(path: &Path) -> fjall::Result<(Database, Keyspace, Keyspace)> {
    let db = Database::builder(path).open()?;
    let a = db.keyspace("a", KeyspaceCreateOptions::default)?;
    let b = db.keyspace("b", KeyspaceCreateOptions::default)?;
    Ok((db, a, b))
}

/// What is in the journal, without the preallocated zeroes: every batch ends with bytes that are not zero.
fn journal(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(path.join("0.jnl"))?
        .take(1_024 * 1_024)
        .read_to_end(&mut bytes)?;

    let len = bytes.iter().rposition(|x| *x != 0).map_or(0, |x| x + 1);
    bytes.truncate(len);
    Ok(bytes)
}

/// Checks that the database holds exactly the first commits, each as a whole, and returns how many.
fn check_prefix(a: &Keyspace, b: &Keyspace, values: &[Vec<u8>]) -> fjall::Result<usize> {
    let count = a.len()?;

    for (i, value) in values.iter().enumerate() {
        let expected = (i < count).then(|| value.clone().into());
        assert_eq!(expected, a.get(i.to_be_bytes())?, "commit {i} of {count}");
        assert_eq!(expected, b.get(i.to_be_bytes())?, "commit {i} of {count}");
    }

    Ok(count)
}

/// After a power loss, any block that was not synced may be missing, in any order.
///
/// Whatever is missing, the database opens with all synced commits, and with
/// a prefix of the others.
fn tear_journal(seed: u64) -> fjall::Result<()> {
    let mut rng = StdRng::seed_from_u64(seed);
    let folder = tempfile::tempdir()?;

    let mut values = vec![];
    let mut synced = (0, 0);

    {
        let (db, a, b) = open(folder.path())?;
        let last_sync = rng.random_range(0..12);

        for i in 0..12 {
            let mut value = vec![0; rng.random_range(0..3 * BLOCK)];
            rng.fill(&mut value[..]);

            let mut batch = db.batch();
            batch.insert(&a, usize::to_be_bytes(i), &*value);
            batch.insert(&b, usize::to_be_bytes(i), &*value);
            batch.commit()?;
            values.push(value);

            if i == last_sync {
                if rng.random() {
                    db.persist(PersistMode::SyncAll)?;
                } else {
                    a.rotate_memtable_and_wait()?;
                }
                synced = (i + 1, journal(folder.path())?.len());
            }
        }
    }

    let mut bytes = journal(folder.path())?;
    let end = bytes.len();

    for block in (synced.1 / BLOCK)..=(end / BLOCK) {
        if rng.random_bool(0.3) {
            let start = (block * BLOCK).max(synced.1);
            bytes[start.min(end)..((block + 1) * BLOCK).min(end)].fill(0);
        }
    }

    bytes.resize(end + BLOCK, 0);
    std::fs::write(folder.path().join("0.jnl"), bytes)?;

    let count = {
        let (db, a, b) = open(folder.path())?;
        let count = check_prefix(&a, &b, &values)?;
        assert!(count >= synced.0, "lost a synced commit");

        // What is written from here on must not be cut off by what was torn
        values.truncate(count);
        values.push(b"after".into());

        let mut batch = db.batch();
        batch.insert(&a, count.to_be_bytes(), "after");
        batch.insert(&b, count.to_be_bytes(), "after");
        batch.commit()?;
        count
    };

    let (_db, a, b) = open(folder.path())?;
    assert_eq!(count + 1, check_prefix(&a, &b, &values)?);

    Ok(())
}

#[test]
fn torn_journal_recovers_a_prefix() -> fjall::Result<()> {
    (0..20).try_for_each(tear_journal)
}
