//! 画面などから心臓部へ送る命令。送った側は返事を待たない。
//! 結果は「状態の写し」と「出来事」に現れる。

use std::path::PathBuf;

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
    /// 複数の配信先を、まとめて加えるか置き換える（全部届くか、1つも届かないか）。
    UpsertDestinations(Vec<DestinationConfig>),
    RemoveDestination(String),
    /// 開始待ち・キー待ちの配信先へ送り始める。入力が来ていない配信先には効かない。
    StartDestinations(Vec<DestinationStart>),
    /// 配信先への送りを止めて、開始待ちに戻す。入力は切らない。
    /// 配信のたびに変わるキーは、ここで忘れる。
    StopDestinations(Vec<String>),
    /// 要確認になった配信先を、もう一度つなぎに行かせる。
    RetryDestination(String),
    /// その入力の録画を始める。入力が来ていなければ効かない。配信先へ送っていなくても録れる。
    StartRecording {
        input: InputId,
        /// 置くフォルダ。無ければ作る。
        dir: PathBuf,
        /// ファイルの名前。同じ名前のファイルがあれば、上書きせずに失敗にする。
        file_name: String,
    },
    /// その入力の録画を止める。失敗して止まっていた録画の知らせも片づける。
    StopRecording(InputId),
    /// 入力のキーを取り替える。いま送っている入力は切らず、次につなぐときから新しいキーになる。
    SetInputKey {
        input: InputId,
        key: Secret,
    },
}

/// 送り始める配信先1件。
#[derive(Debug, Clone)]
pub struct DestinationStart {
    pub id: String,
    /// 配信のたびに変わるキー。いつも同じキーを使う配信先では使わない。
    pub key: Option<Secret>,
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
