//! The store never lets DuckDB download or load an extension on its own: the app makes no
//! network requests (SPEC A-07), and the bundled DuckDB turns both settings on by default.

mod common;

use common::TestDir;
use timeline_reviewer_store::{Store, StoreConfig};

fn setting(c: &timeline_reviewer_store::Conn, name: &str) -> String {
    c.raw()
        .query_row(
            "SELECT value FROM duckdb_settings() WHERE name = ?",
            [name],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
}

#[test]
fn every_store_connection_has_extension_autoinstall_and_autoload_off() {
    let dir = TestDir::new("no-ext");
    let store = Store::open(&StoreConfig::new(dir.cache())).unwrap();
    // The worker connection is a clone of the root one; it sees the same settings.
    let c = store.connect().unwrap();
    for name in ["autoinstall_known_extensions", "autoload_known_extensions"] {
        assert_eq!(setting(&c, name), "false", "{name}");
    }
    store.close();
}
