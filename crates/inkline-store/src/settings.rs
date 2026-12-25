//! The `settings` table: key–value JSON for everything the applications remember.

use rusqlite::{OptionalExtension, params};

use crate::Store;
use crate::error::{Result, storage};

impl Store {
    /// The stored JSON of a setting.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        self.lock()
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                [key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| storage("cannot read the setting", e))
    }

    /// Stores (or replaces) a setting.
    pub fn set_setting(&self, key: &str, value_json: &str, updated_at: i64) -> Result<()> {
        self.lock()
            .execute(
                "INSERT INTO settings (key, value_json, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(key) DO UPDATE SET \
                 value_json = excluded.value_json, updated_at = excluded.updated_at",
                params![key, value_json, updated_at],
            )
            .map_err(|e| storage("cannot save the setting", e))?;
        Ok(())
    }
}
