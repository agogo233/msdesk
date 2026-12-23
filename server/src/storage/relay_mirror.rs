//! 家宽中继设备镜像表持久化实现：由镜像同步任务整表替换，供 `device` 认证模式本地查询。
//!
//! 设计说明：镜像表独立于账号体系（不写入 `users`/`devices` 业务表），避免污染家宽实例
//! 自身的账号与设备目录；查询失败一律由调用方按 fail-closed 语义拒绝。
//!
//! @author kongweiguang

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{
    error::ServerError,
    storage::{SqliteStore, devices::RelayMirrorEntry, map_sqlite_err, parse_rfc3339},
};

impl SqliteStore {
    /// 事务内整表替换设备镜像（先清空再批量写入），并刷新每条记录的同步时间戳。
    ///
    /// 空快照同样执行清空（上游账号全被禁用时应拒绝全部端点），返回写入行数。
    pub async fn replace_relay_mirror(
        &self,
        entries: Vec<RelayMirrorEntry>,
        now: DateTime<Utc>,
    ) -> Result<u64, ServerError> {
        let synced_str = now.to_rfc3339();
        self.with_conn(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(map_sqlite_err)?;
            tx.execute("DELETE FROM relay_mirror_devices", [])
                .map_err(map_sqlite_err)?;
            let mut insert = tx
                .prepare(
                    "INSERT INTO relay_mirror_devices (endpoint_id, disabled, synced_at)
                     VALUES (?1, ?2, ?3)",
                )
                .map_err(map_sqlite_err)?;
            for entry in &entries {
                insert
                    .execute(params![
                        entry.endpoint_id,
                        entry.disabled as i64,
                        synced_str
                    ])
                    .map_err(map_sqlite_err)?;
            }
            drop(insert);
            let written = entries.len() as u64;
            tx.commit().map_err(map_sqlite_err)?;
            Ok(written)
        })
        .await
    }

    /// 按 `endpoint_id` 判定镜像表中的端点是否放行（存在登记且未被禁用）。
    ///
    /// 无记录（镜像尚未同步）与 `disabled = 1` 一律返回 `false`，由认证网关 fail-closed。
    pub async fn mirror_find_active(&self, endpoint_id: String) -> Result<bool, ServerError> {
        self.with_conn(move |conn| {
            let active: Option<bool> = conn
                .query_row(
                    "SELECT disabled = 0 FROM relay_mirror_devices WHERE endpoint_id = ?1",
                    params![endpoint_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(map_sqlite_err)?;
            Ok(active.unwrap_or(false))
        })
        .await
    }

    /// 返回镜像表最近一次成功同步的时间戳（未同步或空表时返回 `None`），供健康诊断与测试断言。
    pub async fn relay_mirror_last_synced(&self) -> Result<Option<DateTime<Utc>>, ServerError> {
        self.with_conn(move |conn| {
            let raw: Option<String> = conn
                .query_row(
                    "SELECT MIN(synced_at) FROM relay_mirror_devices",
                    [],
                    |row| row.get(0),
                )
                .map_err(map_sqlite_err)?;
            let Some(raw) = raw.filter(|value| !value.is_empty()) else {
                return Ok(None);
            };
            Ok(Some(parse_rfc3339(&raw)?))
        })
        .await
    }
}
