//! Derived from cc-switch `src-tauri/src/database/mod.rs` (4.0.50, MIT): the connection
//! wrapper the usage code expects, without cc-switch's provider caches and change hooks.
//! The usage database is AuthBaton's own file; it holds token counts and costs, no credentials.

pub(crate) mod dao;
mod long_context;
mod schema;

use crate::error::AppError;
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

/// 获取数据库的锁，锁中毒时清理后继续使用，见 [`lock_recovering`]。
macro_rules! lock_conn {
    ($mutex:expr) => {
        $crate::database::lock_recovering(&$mutex)?
    };
}

pub(crate) use lock_conn;

/// 持锁的任务 panic 后 `Mutex` 会中毒。这里取回锁内的值，清理成功后清除中毒标记照常返回。
pub(crate) fn lock_recovering<T: RecoverPoisoned>(
    mutex: &Mutex<T>,
) -> Result<MutexGuard<'_, T>, AppError> {
    mutex.lock().or_else(|poisoned| {
        let mut guard = poisoned.into_inner();
        guard.recover_poisoned()?;
        mutex.clear_poison();
        log::warn!("数据库锁因持锁任务 panic 而中毒，已清理后继续使用");
        Ok(guard)
    })
}

/// 锁中毒后、继续使用锁内的值之前要做的清理。
pub(crate) trait RecoverPoisoned {
    fn recover_poisoned(&mut self) -> Result<(), AppError>;
}

impl RecoverPoisoned for Connection {
    fn recover_poisoned(&mut self) -> Result<(), AppError> {
        if !self.is_autocommit() {
            if let Err(e) = self.execute_batch("ROLLBACK") {
                log::error!("数据库锁中毒后回滚未完成的事务失败: {e}");
            }
        }
        if self.is_autocommit() {
            Ok(())
        } else {
            Err(AppError::Database(
                "Mutex lock failed: connection is still in a transaction after poisoning".into(),
            ))
        }
    }
}

impl RecoverPoisoned for Option<crate::services::usage_stats::LogCountCache> {
    fn recover_poisoned(&mut self) -> Result<(), AppError> {
        *self = None;
        Ok(())
    }
}

/// Tables and built-in prices this build creates. Bump it whenever `schema.rs` changes, including
/// a new `seed_model_pricing` from upstream: an older database then gets the new tables and the
/// added prices on its next open, and opening a current one skips both (a query opens it each time).
const SCHEMA_VERSION: i32 = 2;

#[derive(Clone)]
pub struct Database {
    pub(crate) conn: Arc<Mutex<Connection>>,
    /// 请求日志总数缓存，见 `services::usage_stats::LogCountCache`
    pub(crate) log_count_cache: Arc<Mutex<Option<crate::services::usage_stats::LogCountCache>>>,
}

impl Database {
    fn configure_connection(conn: &Connection) -> Result<(), AppError> {
        conn.execute_batch(
            "PRAGMA busy_timeout = 5000;
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -16000;",
        )
        .map_err(|e| AppError::Database(format!("Configure SQLite connection: {e}")))
    }

    fn wrap(mut conn: Connection) -> Result<Self, AppError> {
        if conn.pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0))?
            < SCHEMA_VERSION
        {
            // A dashboard query and the importer can both be the first opener.
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            Self::create_tables_on_conn(&tx)?;
            Self::ensure_model_pricing_seeded_on_conn(&tx)?;
            long_context::reprice(&tx)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            log_count_cache: Arc::new(Mutex::new(None)),
        })
    }

    /// Opens (creating if needed) the usage database at `path`, owner-only.
    pub fn open(path: &Path) -> Result<Self, AppError> {
        if let Some(parent) = path.parent() {
            use std::os::unix::fs::DirBuilderExt;
            // On a fresh install this can be the first process to need AuthBaton's folder, and auth-service
            // refuses to run in one that others can read.
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .map_err(|e| AppError::io(parent, e))?;
        }
        let fresh = !path.exists();
        let conn = Connection::open(path).map_err(|e| AppError::Database(e.to_string()))?;
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        if fresh {
            conn.execute("PRAGMA auto_vacuum = INCREMENTAL;", [])
                .map_err(|e| AppError::Database(e.to_string()))?;
        }
        Self::configure_connection(&conn)?;
        Self::wrap(conn)
    }

    /// 创建内存数据库（用于测试）
    pub fn memory() -> Result<Self, AppError> {
        let conn = Connection::open_in_memory().map_err(|e| AppError::Database(e.to_string()))?;
        conn.execute("PRAGMA auto_vacuum = INCREMENTAL;", [])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Self::configure_connection(&conn)?;
        Self::wrap(conn)
    }

    /// AuthBaton: gives back the pages pruned detail rows left free.
    pub fn reclaim_free_pages(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        Self::incremental_vacuum_on_conn(&conn)
    }

    /// 回收全部空闲页。`PRAGMA incremental_vacuum` 每释放一页产出一行结果，必须读完。
    pub(crate) fn incremental_vacuum_on_conn(conn: &Connection) -> Result<(), AppError> {
        let mut stmt = conn
            .prepare("PRAGMA incremental_vacuum;")
            .map_err(|e| AppError::Database(format!("执行 incremental_vacuum 失败: {e}")))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| AppError::Database(format!("执行 incremental_vacuum 失败: {e}")))?;
        while rows
            .next()
            .map_err(|e| AppError::Database(format!("执行 incremental_vacuum 失败: {e}")))?
            .is_some()
        {}
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Database;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_fresh_folder_is_private() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("AuthManager");
        Database::open(&folder.join("usage.sqlite3")).unwrap();
        // What auth-service checks before it serves from this folder.
        let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
}
