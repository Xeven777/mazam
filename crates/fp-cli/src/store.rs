//! Persistent store (Items 16–18): `redb` posting lists + SQLite metadata.
//! Lives in fp-cli, not fp-core — fp-core stays pure (no IO), so it can
//! still compile to WASM later. SQLite is synchronous `rusqlite` here;
//! the async server crate (Item 20) can switch to sqlx then.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::io::Read;
use std::path::{Path, PathBuf};

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use rusqlite::{Connection, params};

/// hash -> concatenated 8-byte postings `(song_id u32 LE, anchor_frame u32 LE)`
const POSTINGS: TableDefinition<u64, Vec<u8>> = TableDefinition::new("postings");

type Res<T> = Result<T, Box<dyn Error>>;

/// One row of the `tracks` table (metadata API for fp-server).
pub struct TrackInfo {
    pub song_id: u32,
    pub title: String,
    pub duration_ms: i64,
    pub source_path: String,
    pub fingerprint_count: i64,
}

pub struct Store {
    redb: Database,
    conn: Connection,
    dir: PathBuf,
}

/// BLAKE3 hash of a file's bytes — the duplicate-track guard (Item 17).
/// Same bytes under a different name still count as the same song.
pub fn hash_file(path: &Path) -> Res<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

impl Store {
    /// Open (creating if needed) `fingerprints.redb` + `metadata.db` in `dir`.
    pub fn open(dir: &Path) -> Res<Self> {
        std::fs::create_dir_all(dir)?;
        let redb = Database::create(dir.join("fingerprints.redb"))?;
        // Create the table now: reads (load_all/lookup) open it directly
        // and would fail on a fresh database where no song wrote yet.
        let txn = redb.begin_write()?;
        {
            let _table = txn.open_table(POSTINGS)?;
        }
        txn.commit()?;
        let conn = Connection::open(dir.join("metadata.db"))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tracks (
                song_id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                artist TEXT,
                album TEXT,
                duration_ms INTEGER NOT NULL,
                source_path TEXT NOT NULL,
                youtube_id TEXT,
                file_hash TEXT NOT NULL UNIQUE,
                fingerprint_count INTEGER NOT NULL,
                indexed_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )?;
        Ok(Self {
            redb,
            conn,
            dir: dir.to_path_buf(),
        })
    }

    pub fn redb_bytes(&self) -> u64 {
        std::fs::metadata(self.dir.join("fingerprints.redb"))
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// song_id for a file hash, if this exact file was already indexed.
    pub fn find_by_file_hash(&self, file_hash: &str) -> Res<Option<u32>> {
        let mut stmt = self
            .conn
            .prepare("SELECT song_id FROM tracks WHERE file_hash = ?1")?;
        match stmt.query_row(params![file_hash], |r| r.get::<_, i64>(0)) {
            Ok(id) => Ok(Some(id as u32)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(Box::new(e)),
        }
    }

    /// One track's metadata row, if that song_id exists.
    pub fn get_track(&self, song_id: u32) -> Res<Option<TrackInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT song_id, title, duration_ms, source_path, fingerprint_count
             FROM tracks WHERE song_id = ?1",
        )?;
        match stmt.query_row(params![song_id], |r| {
            Ok(TrackInfo {
                song_id: r.get::<_, i64>(0)? as u32,
                title: r.get(1)?,
                duration_ms: r.get(2)?,
                source_path: r.get(3)?,
                fingerprint_count: r.get(4)?,
            })
        }) {
            Ok(t) => Ok(Some(t)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(Box::new(e)),
        }
    }

    /// All tracks' metadata, oldest first (library listing for the UI).
    pub fn list_tracks(&self) -> Res<Vec<TrackInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT song_id, title, duration_ms, source_path, fingerprint_count
             FROM tracks ORDER BY song_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(TrackInfo {
                song_id: r.get::<_, i64>(0)? as u32,
                title: r.get(1)?,
                duration_ms: r.get(2)?,
                source_path: r.get(3)?,
                fingerprint_count: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Index one song: metadata row first (allocates the id), then all its
    /// postings in ONE redb write transaction (Item 17 batching).
    /// If the redb write fails, the metadata row is removed again —
    /// there is no cross-store transaction, this is the compensation.
    pub fn index_song(
        &mut self,
        file_hash: &str,
        source_path: &str,
        title: &str,
        duration_ms: i64,
        fingerprints: &[(u64, u32)],
    ) -> Res<u32> {
        self.conn.execute(
            "INSERT INTO tracks(title, duration_ms, source_path, file_hash, fingerprint_count)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![title, duration_ms, source_path, file_hash, fingerprints.len() as i64],
        )?;
        let song_id = self.conn.last_insert_rowid() as u32;

        // Group this song's postings per hash, packed 8 bytes each.
        let mut grouped: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
        for &(hash, frame) in fingerprints {
            let e = grouped.entry(hash).or_default();
            e.extend_from_slice(&song_id.to_le_bytes());
            e.extend_from_slice(&frame.to_le_bytes());
        }
        let write: Res<()> = (|| {
            let txn = self.redb.begin_write()?;
            {
                let mut table = txn.open_table(POSTINGS)?;
                for (hash, bytes) in &grouped {
                    let mut v = table.get(*hash)?.map(|g| g.value()).unwrap_or_default();
                    v.extend_from_slice(bytes);
                    table.insert(*hash, v)?;
                }
            }
            txn.commit()?;
            Ok(())
        })();
        if let Err(e) = write {
            let _ = self
                .conn
                .execute("DELETE FROM tracks WHERE song_id = ?1", params![song_id]);
            return Err(e);
        }
        Ok(song_id)
    }

    /// Load the whole persisted library back into memory:
    /// `(in-memory db, names indexed by song_id, file_hash -> song_id)`.
    pub fn load_all(&self) -> Res<(fp_core::FingerprintDb, Vec<String>, HashMap<String, u32>)> {
        let mut db = fp_core::FingerprintDb::new();
        let txn = self.redb.begin_read()?;
        let table = txn.open_table(POSTINGS)?;
        for item in table.iter()? {
            let (hash_guard, guard) = item?;
            let hash = hash_guard.value();
            let v = guard.value();
            for chunk in v.chunks_exact(8) {
                let song_id = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
                let frame = u32::from_le_bytes(chunk[4..8].try_into().unwrap());
                db.add_posting(hash, song_id, frame);
            }
        }
        let mut names = vec![String::new()];
        let mut by_hash: HashMap<String, u32> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT song_id, title, file_hash FROM tracks ORDER BY song_id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id, title, fh) = row?;
                let id = id as u32;
                if names.len() <= id as usize {
                    names.resize(id as usize + 1, String::new());
                }
                names[id as usize] = title;
                by_hash.insert(fh, id);
            }
        }
        Ok((db, names, by_hash))
    }

    /// All postings for one hash straight from redb (benchmark path).
    pub fn lookup_postings(&self, hash: u64) -> Res<Vec<(u32, u32)>> {
        let txn = self.redb.begin_read()?;
        let table = txn.open_table(POSTINGS)?;
        match table.get(hash)? {
            Some(g) => Ok(g
                .value()
                .chunks_exact(8)
                .map(|c| {
                    (
                        u32::from_le_bytes(c[0..4].try_into().unwrap()),
                        u32::from_le_bytes(c[4..8].try_into().unwrap()),
                    )
                })
                .collect()),
            None => Ok(Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_find_by_hash() {
        let dir = std::env::temp_dir().join(format!("mazam-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = Store::open(&dir).unwrap();
        let fps = [(111u64, 10u32), (111, 20), (222, 5)];
        let id = st.index_song("abc123", "/music/a.mp3", "a.mp3", 1000, &fps).unwrap();
        assert_eq!(id, 1);
        assert_eq!(st.find_by_file_hash("abc123").unwrap(), Some(1));
        assert_eq!(st.find_by_file_hash("nope").unwrap(), None);
        let (db, names, by_hash) = st.load_all().unwrap();
        assert_eq!(db.lookup(111), [(1, 10), (1, 20)]);
        assert_eq!(names[1], "a.mp3");
        assert_eq!(by_hash["abc123"], 1);
        assert_eq!(st.lookup_postings(111).unwrap(), vec![(1, 10), (1, 20)]);
        drop(st);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
