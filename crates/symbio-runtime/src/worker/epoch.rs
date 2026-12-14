use std::fs::File;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::id::{BuildId, Epoch, WorkerId};
use super::{
    exclusive_lock, read_optional_json, try_exclusive_lock, write_json_atomic, WorkerError,
};

const EPOCH_FILE: &str = "epoch.json";
const EPOCH_LOCK: &str = "epoch.lock";
const WORKER_LEASE: &str = "worker.lock";

#[derive(Debug, Serialize, Deserialize)]
struct EpochRecord {
    version: u8,
    worker: WorkerId,
}

pub struct EpochRegistry {
    /// 智能体地址（运行时的智能体键，epoch 记录用它标识归属）。
    agent_addr: String,
    agent_dir: PathBuf,
}

impl EpochRegistry {
    pub fn new(
        agent_addr: impl Into<String>,
        agent_dir: impl Into<PathBuf>,
    ) -> Result<Self, WorkerError> {
        let agent_addr = agent_addr.into();
        if agent_addr.trim().is_empty() {
            return Err(WorkerError::Invalid("epoch 注册缺少智能体地址".to_string()));
        }
        Ok(Self {
            agent_addr,
            agent_dir: agent_dir.into(),
        })
    }

    pub fn allocate(&self, build_id: BuildId) -> Result<WorkerId, WorkerError> {
        let _lock = self.lock()?;
        let current = self.current_unlocked()?;
        if current.is_some() {
            let _lease = try_exclusive_lock(&self.worker_dir().join(WORKER_LEASE))?;
        }
        let next = match current {
            Some(worker) => worker.epoch().value().checked_add(1),
            None => Some(1),
        }
        .ok_or_else(|| WorkerError::Invalid("epoch 已耗尽".to_string()))?;
        let epoch =
            Epoch::new(next).ok_or_else(|| WorkerError::Invalid("epoch 已耗尽".to_string()))?;
        let worker = WorkerId::new(&self.agent_addr, epoch, build_id)?;
        write_json_atomic(
            &self.worker_dir().join(EPOCH_FILE),
            &EpochRecord {
                version: 1,
                worker: worker.clone(),
            },
        )?;
        Ok(worker)
    }

    pub fn current(&self) -> Result<Option<WorkerId>, WorkerError> {
        let _lock = self.lock()?;
        self.current_unlocked()
    }

    pub(super) fn check_current(&self, worker: &WorkerId) -> Result<File, WorkerError> {
        let lock = self.lock()?;
        self.validate_current_unlocked(worker)?;
        Ok(lock)
    }

    pub(super) fn acquire_current(&self, worker: &WorkerId) -> Result<File, WorkerError> {
        let _lock = self.lock()?;
        self.validate_current_unlocked(worker)?;
        try_exclusive_lock(&self.worker_dir().join(WORKER_LEASE))
    }

    fn validate_current_unlocked(&self, worker: &WorkerId) -> Result<(), WorkerError> {
        match self.current_unlocked()? {
            Some(current) => worker.validate(&current),
            None => Err(WorkerError::Invalid(
                "智能体尚未分配 worker epoch".to_string(),
            )),
        }
    }

    fn lock(&self) -> Result<File, WorkerError> {
        // epoch 校验必须串行等待；Busy 只表示跨 epoch 的 worker 租约仍被持有。
        exclusive_lock(&self.worker_dir().join(EPOCH_LOCK))
    }

    fn current_unlocked(&self) -> Result<Option<WorkerId>, WorkerError> {
        let path = self.worker_dir().join(EPOCH_FILE);
        let Some(record) = read_optional_json::<EpochRecord>(&path)? else {
            return Ok(None);
        };
        if record.version != 1 {
            return Err(WorkerError::Corrupt {
                path,
                message: format!("未知 epoch 记录版本 {}", record.version),
            });
        }
        if record.worker.agent_addr() != self.agent_addr {
            return Err(WorkerError::Corrupt {
                path,
                message: "epoch 记录属于另一个智能体".to_string(),
            });
        }
        Ok(Some(record.worker))
    }

    fn worker_dir(&self) -> PathBuf {
        self.agent_dir.join("worker")
    }
}
