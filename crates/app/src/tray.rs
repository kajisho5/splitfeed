//! 常駐アイコンとメニュー（Windows のタスクトレイ、macOS のメニューバー）。

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use splitfeed_observe::alerts::Shape;

use crate::engine::Engine;

const OPEN: &str = "open-dashboard";
const QUIT: &str = "quit";

enum UserEvent {
    Menu(MenuEvent),
    /// 常駐アイコンの形を変える。
    Shape(Shape),
}

/// 右下に重ねる印。色だけに頼らず、形で分かるようにする。
/// 輪＝どこかの配信先が入り直しを待っている。四角＝人が見る必要がある。
fn badge(shape: Shape, x: u32, y: u32) -> Option<[u8; 4]> {
    const GROUND: [u8; 4] = [0x20, 0x26, 0x2b, 0xff];
    const WARN: [u8; 4] = [0xf0, 0xb4, 0x29, 0xff];
    const STOP: [u8; 4] = [0xff, 0x6b, 0x5e, 0xff];
    // 印の中心は (46, 46)。まわりに地を残して、線と離す。
    let dx = i64::from(x) - 46;
    let dy = i64::from(y) - 46;
    match shape {
        Shape::Normal => None,
        Shape::Retrying => {
            let distance = dx * dx + dy * dy;
            if (8 * 8..=13 * 13).contains(&distance) {
                Some(WARN)
            } else if distance <= 16 * 16 {
                Some(GROUND)
            } else {
                None
            }
        }
        Shape::Attention => {
            let reach = dx.abs().max(dy.abs());
            if reach <= 11 {
                Some(STOP)
            } else if reach <= 14 {
                Some(GROUND)
            } else {
                None
            }
        }
    }
}

/// アイコンの絵。1本の線が3本に分かれる形。明るいトレイでも暗いトレイでも見えるよう、地を付ける。
fn icon(shape: Shape) -> Result<Icon, tray_icon::BadIcon> {
    const SIZE: u32 = 64;
    const GROUND: [u8; 4] = [0x20, 0x26, 0x2b, 0xff];
    const LINE: [u8; 4] = [0xe8, 0xec, 0xee, 0xff];
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let trunk = (12..28).contains(&x) && (30..34).contains(&y);
            let spine = (26..30).contains(&x) && (14..50).contains(&y);
            let branch = (26..52).contains(&x)
                && ((14..18).contains(&y) || (30..34).contains(&y) || (46..50).contains(&y));
            // 角を少し落とす。
            let inner = 4..SIZE - 4;
            let corner = !inner.contains(&x) && !inner.contains(&y);
            let pixel = if corner {
                [0, 0, 0, 0]
            } else if let Some(pixel) = badge(shape, x, y) {
                pixel
            } else if trunk || spine || branch {
                LINE
            } else {
                GROUND
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    Icon::from_rgba(rgba, SIZE, SIZE)
}

/// アイコンに添える説明。
fn tooltip(shape: Shape) -> &'static str {
    match shape {
        Shape::Normal => "SPLITFEED",
        Shape::Retrying => {
            "SPLITFEED：入り直し待ちの配信先があります / a destination is reconnecting"
        }
        Shape::Attention => "SPLITFEED：確かめることがあります / something needs your attention",
    }
}

fn build() -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let menu = Menu::new();
    // 終了は2段にする。配信中に、うっかり選んで止めてしまわないため。
    let quit = Submenu::with_items(
        "終了 / Quit",
        true,
        &[&MenuItem::with_id(
            QUIT,
            "配信を止めて終了する / Stop streaming and quit",
            true,
            None,
        )],
    )?;
    menu.append_items(&[
        &MenuItem::with_id(OPEN, "管理画面を開く / Open dashboard", true, None),
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;
    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(true)
        .with_tooltip("SPLITFEED")
        .with_icon(icon(Shape::Normal)?)
        .build()?)
}

fn open_dashboard(engine: &Engine) {
    match engine.prepare_dashboard() {
        Ok(path) => {
            if let Err(error) = open::that_detached(&path) {
                eprintln!("splitfeed: the browser could not be opened: {error}");
            }
        }
        Err(error) => eprintln!("splitfeed: the dashboard file could not be written: {error}"),
    }
}

/// メニューを出して、終了が選ばれるまで動く。戻らない。
pub fn run(engine: Engine) -> ! {
    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        // Dock には出さない。メニューバーだけに居る。
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }

    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event| {
        // 送れないのは、終了の途中だけ。
        let _ = proxy.send_event(UserEvent::Menu(event));
    })));

    let shapes = event_loop.create_proxy();
    engine.follow_shape(move |shape| {
        // 送れないのは、終了の途中だけ。
        let _ = shapes.send_event(UserEvent::Shape(shape));
    });

    let mut engine = Some(engine);
    let mut tray: Option<TrayIcon> = None;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // macOS では、ここより前にアイコンを作れない。
            Event::NewEvents(StartCause::Init) => match build() {
                Ok(icon) => {
                    tray = Some(icon);
                    // 起動したら、まず管理画面を見せる。
                    if let Some(engine) = &engine {
                        open_dashboard(engine);
                    }
                }
                Err(error) => {
                    eprintln!("splitfeed: the tray icon could not be created: {error}");
                    if let Some(engine) = engine.take() {
                        engine.shutdown();
                    }
                    *control_flow = ControlFlow::ExitWithCode(1);
                }
            },
            Event::UserEvent(UserEvent::Shape(shape)) => {
                if let Some(tray) = &tray {
                    let drawn = icon(shape)
                        .map_err(|error| error.to_string())
                        .and_then(|icon| {
                            tray.set_icon(Some(icon)).map_err(|error| error.to_string())
                        })
                        .and_then(|()| {
                            tray.set_tooltip(Some(tooltip(shape)))
                                .map_err(|error| error.to_string())
                        });
                    if let Err(error) = drawn {
                        eprintln!("splitfeed: the tray icon could not be changed: {error}");
                    }
                }
            }
            Event::UserEvent(UserEvent::Menu(event)) => {
                if event.id == OPEN {
                    if let Some(engine) = &engine {
                        open_dashboard(engine);
                    }
                } else if event.id == QUIT {
                    // アイコンを先に消す（止め終わるまで、押せるものを残さない）。
                    drop(tray.take());
                    if let Some(engine) = engine.take() {
                        engine.shutdown();
                    }
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    })
}
