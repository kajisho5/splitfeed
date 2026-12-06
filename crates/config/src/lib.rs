//! 設定の保存。
//!
//! - [`model`]：設定ファイルの形と検査
//! - [`store`]：読み書き。書くときは別名で書いてから置き換え、直前の正常なものを1つ残す
//! - [`secrets`]：キーの保存。設定ファイルには書かない
//! - [`services`]：配信先のひな形（公式の資料で確かめた値だけ）
//! - [`server_url`]：配信先の URL の読み取り（`rtmp` と `rtmps` だけ。キーや利用者名を含めさせない）

pub mod model;
pub mod secrets;
pub mod server_url;
pub mod services;
pub mod store;

pub use model::{
    ConfigFile, CredentialMode, DestinationEntry, IngestSettings, LimitSettings, NotifySettings,
    RecordingSettings, SetEntry, SetError, StartMode, ValidationError,
};
pub use secrets::{MemorySecrets, SecretError, SecretStore};
pub use services::Service;
pub use store::{Loaded, Store, StoreError};
