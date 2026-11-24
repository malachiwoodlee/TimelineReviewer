//! A-3: concurrent `Store::open` calls leave the process umask exactly as they found it.
//! Own test binary, so no other test touches the umask while this one reads it.

mod common;

use common::TestDir;
use std::sync::{Arc, Barrier};
use timeline_reviewer_store::{Store, StoreConfig};

#[test]
fn concurrent_opens_restore_the_process_umask() {
    // SAFETY: sets a known mask before any thread starts.
    let start = unsafe { libc::umask(0o022) };
    let n = 8;
    let barrier = Arc::new(Barrier::new(n));
    let dirs: Vec<TestDir> = (0..n).map(|_| TestDir::new("umask")).collect();
    let threads: Vec<_> = dirs
        .iter()
        .map(|d| {
            let cache = d.cache();
            let b = barrier.clone();
            std::thread::spawn(move || {
                b.wait();
                for _ in 0..3 {
                    Store::open(&StoreConfig::new(&cache)).unwrap().close();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    // SAFETY: reads the mask by swapping the pre-test one back in.
    let end = unsafe { libc::umask(start) };
    assert_eq!(end, 0o022, "umask after concurrent opens");
}
