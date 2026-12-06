//! 管理画面との窓口。
//!
//! - 待ち受けるのは同じPCの中（127.0.0.1）だけ
//! - 接続元（Host と Origin）を確かめる。知らない所からの要求は断る（[`guard`]）
//! - 一回限りのコードで認証し、合い鍵をクッキーで渡す（[`auth`]）
//! - 状態を変える要求には CSRF 用の合言葉が要る。GET では何も変えない
//! - 画面からの操作は [`service`] が「保存してから心臓部へ命令」に直す
//!
//! 心臓部の送受信はここを通らない。ここが止まっても中継は続く。

pub mod assets;
pub mod auth;
pub mod canary;
pub mod checks;
pub mod extras;
pub mod guard;
pub mod routes;
pub mod service;

pub use assets::Assets;
pub use auth::Auth;
pub use extras::{FolderOpener, Notifier};
pub use routes::{AppState, router, serve};
pub use service::{Around, Boot, BootError, Loaded, Notice, Service, boot};
