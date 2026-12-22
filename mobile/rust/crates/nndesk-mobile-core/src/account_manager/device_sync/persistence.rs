//! 设备批次与 Vault 的补偿提交边界，独立于主机列表的网络、同步与暂存逻辑。
//!
//! @author kongweiguang

use super::super::{MOBILE_ACCOUNT_VAULT_KEY, MobileAccountManager, StoredMobileAccount};
use super::StagedDeviceWrite;
use crate::error::MobileError;

fn with_rollback_errors(primary: MobileError, errors: Vec<MobileError>) -> MobileError {
    if errors.is_empty() {
        return primary;
    }
    let detail = errors
        .iter()
        .map(|err| err.to_string())
        .collect::<Vec<_>>()
        .join("; ");
    MobileError::storage(format!("{primary}; 补偿回滚失败：{detail}"))
}

impl MobileAccountManager {
    /// 设备批次先落库、Vault 最后提交；设备失败不必改动凭据，Vault 失败则补偿设备并恢复旧值。
    /// 单个 `save_device` 本身是 SQLite 事务，这里补偿的是跨设备、跨 Vault 的批次边界。
    pub(super) async fn persist_staged_sync(
        &self,
        writes: &[StagedDeviceWrite],
        updated: &StoredMobileAccount,
    ) -> Result<(), MobileError> {
        let encoded = serde_json::to_vec(updated)
            .map_err(|err| MobileError::storage(format!("序列化账号凭据失败：{err}")))?;
        // 在任何设备写入前取得 Vault 旧值；读取失败时尚未产生需要回滚的设备变更。
        let previous_vault = self.vault.load_secret(MOBILE_ACCOUNT_VAULT_KEY).await?;

        for (index, write) in writes.iter().enumerate() {
            if let Err(err) = self.device_repo.save_device(&write.device).await {
                // 当前写入也纳入回滚，兼容“落库后返回错误”的仓储实现；此时 Vault 尚未改变。
                let errors = self.rollback_device_writes(&writes[..=index]).await;
                return Err(with_rollback_errors(err.into(), errors));
            }
        }

        if let Err(err) = self
            .vault
            .store_secret(MOBILE_ACCOUNT_VAULT_KEY, &encoded)
            .await
        {
            let mut errors = self.rollback_device_writes(writes).await;
            if let Err(rollback_err) = self.restore_vault(previous_vault.as_deref()).await {
                errors.push(rollback_err);
            }
            return Err(with_rollback_errors(err.into(), errors));
        }
        Ok(())
    }

    /// 逆序补偿已尝试的设备写入；新设备删除、旧设备恢复原聚合，且尽量执行完全部回滚。
    async fn rollback_device_writes(&self, writes: &[StagedDeviceWrite]) -> Vec<MobileError> {
        let mut errors = Vec::new();
        for write in writes.iter().rev() {
            let result = match &write.previous {
                Some(previous) => self.device_repo.save_device(previous).await.map(|_| ()),
                None => self
                    .device_repo
                    .delete_device(write.device.id)
                    .await
                    .map(|_| ()),
            };
            if let Err(err) = result {
                errors.push(err.into());
            }
        }
        errors
    }

    async fn restore_vault(&self, previous: Option<&[u8]>) -> Result<(), MobileError> {
        let result = match previous {
            Some(raw) => self.vault.store_secret(MOBILE_ACCOUNT_VAULT_KEY, raw).await,
            None => self.vault.delete_secret(MOBILE_ACCOUNT_VAULT_KEY).await,
        };
        result.map_err(MobileError::from)
    }
}
