//! 常駐アイコンなしで動かす（アイコンを出せないOS、テスト、`--headless`）。
//!
//! 標準入力から1行ずつ命令を受ける：`open`（管理画面を開くファイルを書いて場所を出す）、`quit`。
//! 一回限りのコードそのものは、どこにも出さない。

use tokio::io::{AsyncBufReadExt, BufReader};

use crate::engine::Engine;

#[cfg(unix)]
async fn terminated() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut stream) => {
            stream.recv().await;
        }
        // 合図を受け取れない環境では、Ctrl+C か `quit` で止める。
        Err(_) => std::future::pending().await,
    }
}

#[cfg(not(unix))]
async fn terminated() {
    std::future::pending().await
}

pub fn run(engine: Engine) -> std::io::Result<()> {
    let waiter = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    println!(
        "ready admin={} ingest={} (commands: open, quit)",
        engine.admin(),
        engine.ingest()
    );
    waiter.block_on(async {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        let mut input_open = true;
        loop {
            tokio::select! {
                result = tokio::signal::ctrl_c() => {
                    result?;
                    break;
                }
                () = terminated() => break,
                line = lines.next_line(), if input_open => match line? {
                    Some(line) => match line.trim() {
                        "open" => match engine.prepare_dashboard() {
                            Ok(path) => println!("open {}", path.display()),
                            Err(error) => println!("error {error}"),
                        },
                        "quit" => break,
                        "" => {}
                        _ => println!("error unknown command"),
                    },
                    // 入力が閉じられても、動き続ける。
                    None => input_open = false,
                },
            }
        }
        Ok::<(), std::io::Error>(())
    })?;
    engine.shutdown();
    Ok(())
}
