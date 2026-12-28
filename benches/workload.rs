//! CPU time per operation, which other programs on the machine disturb less than the clock.
//!
//! `cargo bench` runs all, `cargo bench -- commit` those whose name contains `commit`.

use fjall::{Database, Keyspace, KeyspaceCreateOptions};
use std::{hint::black_box, sync::Barrier};

const KEYS: u32 = 10_000;
const ROUNDS: usize = 9;

/// Nanoseconds this thread has run for
fn cpu_time() -> u64 {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").expect("needs Linux");
    let ran = stat.split(' ').next().expect("should have a first field");
    ran.parse().expect("should be a number")
}

/// Runs `op` on each thread, and prints the median of all rounds
fn measure(name: &str, threads: usize, count: u32, op: impl Fn(usize, u32) + Sync) {
    if std::env::args()
        .skip(1)
        .any(|x| !x.starts_with('-') && !name.contains(&x))
    {
        return;
    }

    let round = || {
        let start = Barrier::new(threads);

        let worker = &|thread| {
            start.wait();
            let before = cpu_time();
            (0..count).for_each(|i| op(thread, i));
            cpu_time() - before
        };

        let sum: u64 = std::thread::scope(|s| {
            let workers: Vec<_> = (0..threads).map(|i| s.spawn(move || worker(i))).collect();
            workers
                .into_iter()
                .map(|x| x.join().expect("should run"))
                .sum()
        });

        sum / (threads as u64 * u64::from(count))
    };

    round();
    let mut rounds: Vec<_> = (0..ROUNDS).map(|_| round()).collect();
    rounds.sort_unstable();
    println!("{name:<40} {:>8} ns", rounds[ROUNDS / 2]);
}

fn commits(db: &Database, keyspaces: &[Keyspace]) {
    let key = |i: u32| (i % KEYS).to_be_bytes();

    measure("insert", 1, 50_000, |_, i| {
        keyspaces[0]
            .insert(key(i), [7; 128])
            .expect("should insert");
    });

    for (items, across) in [(1, 1), (8, 1), (64, 1), (8, 8)] {
        let name = format!("commit of {items} in {across} keyspaces");

        measure(&name, 1, 50_000 / items, |_, i| {
            let mut batch = db.batch();
            for x in 0..items {
                let keyspace = &keyspaces[(x % across) as usize];
                batch.insert(keyspace, key(i * items + x), [7; 128]);
            }
            batch.commit().expect("should commit");
        });
    }
}

fn reads(keyspaces: &[Keyspace]) {
    for threads in [1, 8] {
        for (name, apart) in [("one keyspace", 0), ("a keyspace each", 1)] {
            let name = format!("get by {threads} threads, {name}");

            measure(&name, threads, 100_000, |thread, i| {
                // Not the same key at the same time, as threads would then share its value
                let key = ((i * 7 + thread as u32 * 1_111) % KEYS).to_be_bytes();
                black_box(keyspaces[thread * apart].get(key).expect("should read"));
            });
        }
    }

    measure("scan of 100", 1, 1_000, |_, i| {
        let start = (i * 7 % (KEYS - 100)).to_be_bytes();
        let count = keyspaces[0].range(start..).take(100).count();
        assert_eq!(100, black_box(count));
    });
}

fn main() -> fjall::Result<()> {
    let folder = tempfile::tempdir()?;
    let db = Database::builder(&folder).open()?;

    let keyspaces = (0..8)
        .map(|i| db.keyspace(&i.to_string(), KeyspaceCreateOptions::default))
        .collect::<fjall::Result<Vec<_>>>()?;

    for keyspace in &keyspaces {
        for i in 0..KEYS {
            keyspace.insert(i.to_be_bytes(), [7; 128])?;
        }
    }

    reads(&keyspaces);
    commits(&db, &keyspaces);

    let folder = tempfile::tempdir()?;
    let open = || Database::builder(&folder).open().expect("should open");

    {
        let tree = open().keyspace("default", KeyspaceCreateOptions::default)?;
        for i in 0..KEYS {
            tree.insert(i.to_be_bytes(), [7; 1_024])?;
        }
    }

    measure("open with 10,000 commits in the journal", 1, 1, |_, _| {
        black_box(open());
    });

    Ok(())
}
