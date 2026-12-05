//! 全体のメモリ予算。
//!
//! 映像・音声の中身（ペイロード）は、配信先がいくつあっても1つだけ持ち、参照で共有する。
//! ここでは「実際に確保しているペイロードの合計バイト数」を数える。
//! [`Payload`] が最後の1つまで手放されたときに、その分を予算へ戻す。

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytes::Bytes;
use tokio::sync::Notify;
use tokio::time::Instant;

#[derive(Debug)]
pub struct Budget {
    used: AtomicU64,
    limit: u64,
    released: Notify,
}

impl Budget {
    pub fn new(limit: u64) -> Arc<Self> {
        Arc::new(Self {
            used: AtomicU64::new(0),
            limit,
            released: Notify::new(),
        })
    }

    /// いま確保しているペイロードの合計バイト数。
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Acquire)
    }

    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// 予算に収まるなら、その分を数えて [`Payload`] にする。収まらなければ中身を返す。
    pub fn try_charge(self: &Arc<Self>, bytes: Bytes) -> Result<Payload, Bytes> {
        let len = bytes.len() as u64;
        let mut current = self.used.load(Ordering::Acquire);
        loop {
            if current + len > self.limit {
                return Err(bytes);
            }
            match self.used.compare_exchange_weak(
                current,
                current + len,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Ok(Payload {
                        bytes,
                        budget: Arc::clone(self),
                    });
                }
                Err(actual) => current = actual,
            }
        }
    }

    /// 予算が空くのを `deadline` まで待って数える。間に合わなければ中身を返す。
    pub async fn charge_until(
        self: &Arc<Self>,
        mut bytes: Bytes,
        deadline: Instant,
    ) -> Result<Payload, Bytes> {
        loop {
            // 先に待ち受けを登録してから試す。試したあとに空いた分を見逃さないため。
            let released = self.released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            match self.try_charge(bytes) {
                Ok(payload) => return Ok(payload),
                Err(returned) => bytes = returned,
            }
            if tokio::time::timeout_at(deadline, released).await.is_err() {
                return Err(bytes);
            }
        }
    }
}

/// 予算に数えられている、読み取り専用のペイロード。
#[derive(Debug)]
pub struct Payload {
    bytes: Bytes,
    budget: Arc<Budget>,
}

impl Payload {
    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }
}

impl Deref for Payload {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for Payload {
    fn drop(&mut self) {
        self.budget
            .used
            .fetch_sub(self.bytes.len() as u64, Ordering::AcqRel);
        self.budget.released.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn counts_once_and_returns_on_drop() {
        let budget = Budget::new(100);
        let a = budget.try_charge(Bytes::from(vec![0u8; 60])).unwrap();
        assert_eq!(budget.used(), 60);
        assert!(budget.try_charge(Bytes::from(vec![0u8; 41])).is_err());
        let b = budget.try_charge(Bytes::from(vec![0u8; 40])).unwrap();
        assert_eq!(budget.used(), 100);
        drop(a);
        assert_eq!(budget.used(), 40);
        drop(b);
        assert_eq!(budget.used(), 0);
    }

    #[tokio::test]
    async fn waits_for_release_until_deadline() {
        let budget = Budget::new(10);
        let held = budget.try_charge(Bytes::from(vec![0u8; 10])).unwrap();
        let deadline = Instant::now() + Duration::from_millis(50);
        assert!(
            budget
                .charge_until(Bytes::from(vec![0u8; 5]), deadline)
                .await
                .is_err()
        );

        let waiter = {
            let budget = Arc::clone(&budget);
            tokio::spawn(async move {
                let deadline = Instant::now() + Duration::from_secs(5);
                budget
                    .charge_until(Bytes::from(vec![0u8; 5]), deadline)
                    .await
                    .is_ok()
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(held);
        assert!(waiter.await.unwrap());
        assert_eq!(budget.used(), 0);
    }
}
