//! 画面などから心臓部へ送る命令。送った側は返事を待たない。
//! 結果は「状態の写し」と「出来事」に現れる。

use thiserror::Error;

use crate::model::{ConfigError, DestinationConfig, InputId, Secret};

#[derive(Debug, Clone)]
pub enum Command {
    /// 受付を始める（OBS からの入力を待ち受ける）。
    StartRelay,
    /// 受付を止める。入力を切り、配信先は残りを送り切ってから閉じる。
    StopRelay,
    /// 配信先を加える、または同じ ID のものを置き換える。
    UpsertDestination(DestinationConfig),
    RemoveDestination(String),
    /// 要確認になった配信先を、もう一度つなぎに行かせる。
    RetryDestination(String),
    /// 入力のキーを取り替える。いま送っている入力は切らず、次につなぐときから新しいキーになる。
    SetInputKey {
        input: InputId,
        key: Secret,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CommandError {
    #[error("the relay is busy; try again")]
    Busy,
    #[error("the relay has shut down")]
    Closed,
    #[error(transparent)]
    Invalid(#[from] ConfigError),
}
