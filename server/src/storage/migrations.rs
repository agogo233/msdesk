//! SQLite 表结构初始化模块：通过 `PRAGMA user_version` 维护单一规范化 Schema v1。
//!
//! 设计说明：
//! - 预发布阶段收口历史 `V1 -> V2 -> V3` 增量 `ALTER TABLE` 链与启动期全表修复扫描，
//!   统一落到带 `CHECK` 约束的规范化 Schema v1，降低新库初始化与维护复杂度。
//! - 拒绝高于当前服务端支持版本的未来 `user_version`，防止旧版二进制静默损坏新版数据库。
//! - msdesk 存量库仍以旧 `schema_migrations` 表维护版本（最高 v5，双路收敛版），其
//!   `PRAGMA user_version` 恒为 0；首次以本模块打开时走规范 DDL 的 `IF NOT EXISTS`
//!   路径建齐缺失对象，再按列存在性幂等补齐历史列（`role`/`wol_port`/
//!   `host_endpoint_id`/`client_kind`），保证 v1..v5 任一存量库无损升级。
//!   `relay_mirror_devices` 表与 `idx_devices_endpoint_id` 索引为 msdesk 扩展对象，
//!   由版本门外的扩展 DDL 每次启动幂等创建，保证全新库与上游存量库同样具备。
//!
//! @author kongweiguang

use rusqlite::{Connection, TransactionBehavior, params};

use crate::{error::ServerError, storage::map_sqlite_err};

/// 当前服务端支持的规范化 SQLite Schema 版本号（存储在 `PRAGMA user_version`）。
pub(super) const CURRENT_SCHEMA_VERSION: i64 = 1;

/// 规范化 Schema v1 建表与索引 DDL。
///
/// 约束说明：
/// - `users.disabled` 与 `devices.favorite` 限定为 `0 | 1` 布尔整型；
/// - `devices.role` 限定为 `'host' | 'controller'`；
/// - `idx_sessions_expires_at` 与部分索引 `idx_sessions_revoked_at` 共同支撑
///   `purge_expired_and_revoked_sessions` 的索引加速清理（零全表扫描）；
const SCHEMA_V1_DDL: &str = "
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    created_at TEXT NOT NULL,
    disabled INTEGER NOT NULL DEFAULT 0 CHECK (disabled IN (0, 1))
);

CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    revoked_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expires_at ON sessions(expires_at);
CREATE INDEX IF NOT EXISTS idx_sessions_revoked_at ON sessions(revoked_at)
    WHERE revoked_at IS NOT NULL;

CREATE TABLE IF NOT EXISTS devices (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    endpoint_id TEXT NOT NULL,
    name TEXT NOT NULL,
    os TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'host' CHECK (role IN ('host', 'controller')),
    favorite INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1)),
    wol_mac TEXT,
    wol_broadcast TEXT,
    wol_port INTEGER,
    host_endpoint_id TEXT,
    client_kind TEXT,
    relay_url TEXT,
    direct_addrs_json TEXT NOT NULL DEFAULT '[]',
    last_seen_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, endpoint_id)
);
CREATE INDEX IF NOT EXISTS idx_devices_user_last_seen
    ON devices(user_id, last_seen_at DESC);

CREATE TABLE IF NOT EXISTS unbound_hosts (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    endpoint_id TEXT NOT NULL,
    unbound_at TEXT NOT NULL,
    PRIMARY KEY (user_id, endpoint_id)
);
";

/// msdesk 扩展对象 DDL（家宽镜像表与端点单列索引）。
///
/// 与版本门解耦、每次启动无条件幂等创建：上游存量库可能已是
/// `user_version = 1`，此时规范 DDL 不再执行，若扩展对象仍留在门内，
/// 镜像表缺失会令镜像同步恒失败并全拒绝中继准入，故必须门外创建。
const EXTENSIONS_DDL: &str = "
CREATE INDEX IF NOT EXISTS idx_devices_endpoint_id ON devices(endpoint_id);

CREATE TABLE IF NOT EXISTS relay_mirror_devices (
    endpoint_id TEXT PRIMARY KEY,
    disabled INTEGER NOT NULL DEFAULT 0,
    synced_at TEXT NOT NULL
);
";

/// 原子初始化规范化 Schema v1，并拒绝高于当前服务端版本的未来 `PRAGMA user_version`。
pub(super) fn run_migrations(conn: &mut Connection) -> Result<(), ServerError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(map_sqlite_err)?;

    let current: i64 = tx
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(map_sqlite_err)?;

    if current > CURRENT_SCHEMA_VERSION {
        return Err(ServerError::Storage(format!(
            "数据库 schema 版本 v{current} 高于当前服务端支持的最高版本 v{CURRENT_SCHEMA_VERSION}"
        )));
    }

    if current < CURRENT_SCHEMA_VERSION {
        tx.execute_batch(SCHEMA_V1_DDL).map_err(map_sqlite_err)?;
        // 存量旧库的 devices 表已在增量链下建出（IF NOT EXISTS 不会补列），
        // 按列存在性幂等补齐 role/WoL/关联/来源列；全新库列已齐全，本步为无操作。
        for (column, definition) in [
            ("role", "TEXT NOT NULL DEFAULT 'host'"),
            ("wol_port", "INTEGER"),
            ("host_endpoint_id", "TEXT"),
            ("client_kind", "TEXT"),
        ] {
            if !table_has_column(&tx, "devices", column)? {
                tx.execute_batch(&format!(
                    "ALTER TABLE devices ADD COLUMN {column} {definition};"
                ))
                .map_err(map_sqlite_err)?;
            }
        }
        tx.execute_batch(&format!("PRAGMA user_version = {CURRENT_SCHEMA_VERSION};"))
            .map_err(map_sqlite_err)?;
    }

    tx.execute_batch(EXTENSIONS_DDL).map_err(map_sqlite_err)?;

    tx.commit().map_err(map_sqlite_err)?;
    Ok(())
}

fn table_has_column(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    column: &str,
) -> Result<bool, ServerError> {
    let exists: i64 = tx
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM pragma_table_info(?1) WHERE LOWER(name) = LOWER(?2)
             )",
            params![table, column],
            |row| row.get(0),
        )
        .map_err(map_sqlite_err)?;
    Ok(exists != 0)
}
