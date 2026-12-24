// feature_id: v3.config_mgmt_core
// Revision ledger 跨进程串行化回归（BUG-0031）。
//
// 不变式：并发 append 的每一个成功返回值都必须对应账本里一条独立条目，
// 且 seq 连续唯一（1..=N）。未持锁的 `read -> seq+1 -> 整文件替换`
// 会让两个进程读到同一份旧账本、算出同一个 seq，后写者覆盖先写者。
use routecodex_v3_config_mgmt::RevisionStore;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_ledger() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rcc-revision-ledger-concurrency-{}-{}",
        std::process::id(),
        TEST_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).expect("create temp home");
    dir.join("state").join("config-revisions.json")
}

/// 子进程工作体：只有被父测试显式指定时才会执行。
/// `RCC_LEDGER_CHILD_PATH` / `RCC_LEDGER_CHILD_COUNT` 由父进程注入。
#[test]
fn ledger_child_append_worker() {
    let Ok(path) = std::env::var("RCC_LEDGER_CHILD_PATH") else {
        return;
    };
    let count: usize = std::env::var("RCC_LEDGER_CHILD_COUNT")
        .expect("child append count")
        .parse()
        .expect("child append count is a number");
    let store = RevisionStore::new(PathBuf::from(path));
    for index in 0..count {
        store
            .append(
                "child.append",
                "config.toml",
                &format!("child {} round {}", std::process::id(), index),
                None,
                "hash",
                "committed",
            )
            .expect("child append");
    }
}

/// 同进程多实例并发：每个 store 实例独立 `open()` 同一锁文件，flock 仍互斥。
#[test]
fn concurrent_appends_in_one_process_keep_every_entry() {
    let path = temp_ledger();
    let writers = 8;
    let per_writer = 8;
    let mut handles = Vec::new();
    for writer in 0..writers {
        let store = RevisionStore::new(path.clone());
        handles.push(std::thread::spawn(move || {
            let mut seqs = Vec::new();
            for round in 0..per_writer {
                let revision = store
                    .append(
                        "thread.append",
                        "config.toml",
                        &format!("writer {writer} round {round}"),
                        None,
                        "hash",
                        "committed",
                    )
                    .expect("append");
                seqs.push(revision.seq);
            }
            seqs
        }));
    }
    let mut reported = Vec::new();
    for handle in handles {
        reported.extend(handle.join().expect("writer join"));
    }
    let listed = RevisionStore::new(path).list().expect("list revisions");
    assert_eq!(
        listed.len(),
        writers * per_writer,
        "every successful append must leave one ledger entry"
    );
    let mut seqs: Vec<u64> = listed.iter().map(|revision| revision.seq).collect();
    seqs.sort_unstable();
    let expected: Vec<u64> = (1..=(writers * per_writer) as u64).collect();
    assert_eq!(seqs, expected, "ledger seq must be unique and contiguous");
    reported.sort_unstable();
    assert_eq!(reported, expected, "reported seq must equal ledger seq");
}

/// 跨进程并发：两个真实子进程各自 append，账本必须无丢失、无重号。
#[test]
fn concurrent_appends_across_processes_keep_every_entry() {
    let path = temp_ledger();
    let children = 2;
    let per_child = 10;
    let exe = std::env::current_exe().expect("current test binary");
    let mut workers = Vec::new();
    for _ in 0..children {
        workers.push(
            Command::new(&exe)
                .args([
                    "--exact",
                    "ledger_child_append_worker",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env("RCC_LEDGER_CHILD_PATH", &path)
                .env("RCC_LEDGER_CHILD_COUNT", per_child.to_string())
                .spawn()
                .expect("spawn child appender"),
        );
    }
    for mut worker in workers {
        let status = worker.wait().expect("child exit");
        assert!(status.success(), "child appender failed: {status}");
    }
    let listed = RevisionStore::new(path).list().expect("list revisions");
    assert_eq!(
        listed.len(),
        children * per_child,
        "cross-process appends must not overwrite each other"
    );
    let mut seqs: Vec<u64> = listed.iter().map(|revision| revision.seq).collect();
    seqs.sort_unstable();
    let expected: Vec<u64> = (1..=(children * per_child) as u64).collect();
    assert_eq!(
        seqs, expected,
        "cross-process seq must be unique and contiguous"
    );
}
