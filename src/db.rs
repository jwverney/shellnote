use std::path::Path;

use anyhow::Result;
use chrono::Local;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
}

pub struct Database {
    connection: Connection,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open(path)?;
        connection.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS notes (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                title      TEXT NOT NULL,
                body       TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                deleted_at TEXT
            );

            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;

        let has_deleted_at: bool = connection.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM pragma_table_info('notes') WHERE name = 'deleted_at'
            )",
            [],
            |row| row.get(0),
        )?;
        if !has_deleted_at {
            connection.execute("ALTER TABLE notes ADD COLUMN deleted_at TEXT", [])?;
        }

        Ok(Self { connection })
    }

    pub fn create_note(&self, title: &str) -> Result<Note> {
        let now = timestamp();
        self.connection.execute(
            "INSERT INTO notes (title, body, created_at, updated_at)
             VALUES (?1, '', ?2, ?2)",
            params![title, now],
        )?;

        Ok(Note {
            id: self.connection.last_insert_rowid(),
            title: title.to_owned(),
            body: String::new(),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn save_note(&self, note: &mut Note) -> Result<()> {
        note.updated_at = timestamp();
        self.connection.execute(
            "UPDATE notes
             SET title = ?1, body = ?2, updated_at = ?3
             WHERE id = ?4 AND deleted_at IS NULL",
            params![note.title, note.body, note.updated_at, note.id],
        )?;
        Ok(())
    }

    pub fn delete_note(&self, id: i64) -> Result<()> {
        self.connection
            .execute("DELETE FROM notes WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn archive_note(&self, id: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE notes SET deleted_at = ?1 WHERE id = ?2 AND deleted_at IS NULL",
            params![timestamp(), id],
        )?;
        Ok(())
    }

    pub fn purge_expired_archives(&self) -> Result<usize> {
        self.connection
            .execute(
                "DELETE FROM notes
                 WHERE deleted_at IS NOT NULL
                   AND julianday(deleted_at) < julianday('now', '-30 days')",
                [],
            )
            .map_err(Into::into)
    }

    pub fn rename_note(&self, id: i64, title: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE notes
             SET title = ?1, updated_at = ?2
             WHERE id = ?3 AND deleted_at IS NULL",
            params![title, timestamp(), id],
        )?;
        Ok(())
    }

    pub fn latest_note(&self) -> Result<Option<Note>> {
        self.connection
            .query_row(
                "SELECT id, title, body, created_at, updated_at
                 FROM notes
                 WHERE deleted_at IS NULL
                 ORDER BY updated_at DESC, id DESC
                 LIMIT 1",
                [],
                row_to_note,
            )
            .optional()
            .map_err(Into::into)
    }

    #[cfg(test)]
    pub fn search_notes(&self, query: &str) -> Result<Vec<Note>> {
        let pattern = format!("%{query}%");
        let mut statement = self.connection.prepare(
            "SELECT id, title, body, created_at, updated_at
             FROM notes
             WHERE deleted_at IS NULL
               AND (?1 = '' OR title LIKE ?2 OR body LIKE ?2)
             ORDER BY updated_at DESC, id DESC
             LIMIT 100",
        )?;

        let notes = statement
            .query_map(params![query, pattern], row_to_note)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(notes)
    }

    pub fn list_notes(&self) -> Result<Vec<Note>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, body, created_at, updated_at
             FROM notes
             WHERE deleted_at IS NULL
             ORDER BY updated_at DESC, id DESC
             LIMIT 100",
        )?;
        let notes = statement
            .query_map([], row_to_note)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(notes)
    }

    pub fn find_notes(&self, query: &str) -> Result<Vec<Note>> {
        self.query_notes(
            "SELECT id, title, body, created_at, updated_at
             FROM notes
             WHERE deleted_at IS NULL
               AND (
                    ?1 = ''
                    OR title LIKE ?2
                    OR created_at LIKE ?2
                    OR updated_at LIKE ?2
               )
             ORDER BY updated_at DESC, id DESC
             LIMIT 100",
            query,
        )
    }

    pub fn grep_notes(&self, query: &str) -> Result<Vec<Note>> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        self.query_notes(
            "SELECT id, title, body, created_at, updated_at
             FROM notes
             WHERE deleted_at IS NULL AND body LIKE ?2
             ORDER BY updated_at DESC, id DESC
             LIMIT 100",
            query,
        )
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.connection
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(Into::into)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.connection.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    fn query_notes(&self, sql: &str, query: &str) -> Result<Vec<Note>> {
        let pattern = format!("%{query}%");
        let mut statement = self.connection.prepare(sql)?;
        let notes = statement
            .query_map(params![query, pattern], row_to_note)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(notes)
    }
}

pub fn default_title() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn timestamp() -> String {
    Local::now().to_rfc3339()
}

fn row_to_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get(0)?,
        title: row.get(1)?,
        body: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_saves_and_searches_notes() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(&directory.path().join("notes.sqlite3")).unwrap();

        let mut note = db.create_note("Launch thoughts").unwrap();
        note.body = "Remember the orange button".to_owned();
        db.save_note(&mut note).unwrap();

        assert_eq!(db.latest_note().unwrap().unwrap().title, "Launch thoughts");
        assert_eq!(db.search_notes("orange").unwrap(), vec![note]);
        assert!(db.search_notes("missing").unwrap().is_empty());
    }

    #[test]
    fn persists_settings() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(&directory.path().join("notes.sqlite3")).unwrap();

        assert_eq!(db.setting("theme").unwrap(), None);
        db.set_setting("theme", "forest").unwrap();
        assert_eq!(db.setting("theme").unwrap().as_deref(), Some("forest"));
    }

    #[test]
    fn deletes_a_note() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(&directory.path().join("notes.sqlite3")).unwrap();
        let note = db.create_note("Temporary").unwrap();

        db.delete_note(note.id).unwrap();

        assert!(db.latest_note().unwrap().is_none());
    }

    #[test]
    fn archives_a_note_without_immediately_deleting_its_row() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(&directory.path().join("notes.sqlite3")).unwrap();
        let note = db.create_note("Archived").unwrap();

        db.archive_note(note.id).unwrap();

        assert!(db.latest_note().unwrap().is_none());
        assert!(db.list_notes().unwrap().is_empty());
        let row_count: i64 = db
            .connection
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE id = ?1",
                [note.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(row_count, 1);
    }

    #[test]
    fn purges_only_archives_older_than_thirty_days() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(&directory.path().join("notes.sqlite3")).unwrap();
        let expired = db.create_note("Expired").unwrap();
        let recent = db.create_note("Recent").unwrap();
        db.archive_note(expired.id).unwrap();
        db.archive_note(recent.id).unwrap();
        db.connection
            .execute(
                "UPDATE notes SET deleted_at = '2000-01-01T00:00:00+00:00' WHERE id = ?1",
                [expired.id],
            )
            .unwrap();

        assert_eq!(db.purge_expired_archives().unwrap(), 1);
        let remaining: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 1);
    }

    #[test]
    fn renames_a_note() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(&directory.path().join("notes.sqlite3")).unwrap();
        let note = db.create_note("Before").unwrap();

        db.rename_note(note.id, "After").unwrap();

        assert_eq!(db.latest_note().unwrap().unwrap().title, "After");
    }

    #[test]
    fn finds_notes_by_name_or_date_and_greps_the_body() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(&directory.path().join("notes.sqlite3")).unwrap();
        let mut note = db.create_note("Exposure ideas").unwrap();
        note.body = "Remember the orange processing state".to_owned();
        db.save_note(&mut note).unwrap();

        assert_eq!(db.find_notes("Exposure").unwrap().len(), 1);
        assert_eq!(db.find_notes(&note.created_at[..10]).unwrap().len(), 1);
        assert_eq!(db.grep_notes("orange").unwrap().len(), 1);
        assert!(db.grep_notes("Exposure").unwrap().is_empty());
        assert!(db.grep_notes("").unwrap().is_empty());
    }
}
