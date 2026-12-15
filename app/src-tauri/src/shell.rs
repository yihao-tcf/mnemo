//! 窗口外壳：托盘图标、关闭时最小化到托盘、开机自启、⌘Q 连按两次或长按才退出。
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Runtime, WindowEvent};
use tauri_plugin_autostart::ManagerExt;

const MAIN: &str = "main";

#[tauri::command]
pub fn quit_application(app: AppHandle) {
    app.exit(0);
}

/// 显示并聚焦主窗口（从托盘、Dock 或第二次启动时调用）
pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn english() -> bool {
    crate::settings::load().language.as_deref() == Some("en")
}

/// 主程序的句柄（托盘角标用；devbridge / 测试里没有）
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

pub fn remember_app(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// 托盘角标：主动层「需要你」里 60 分以上的张数（macOS 显示在图标旁边；0 = 不显示）
pub fn set_tray_badge(n: usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static LAST: AtomicUsize = AtomicUsize::new(usize::MAX);
    if LAST.swap(n, Ordering::SeqCst) == n {
        return;
    }
    if let Some(app) = APP.get() {
        if let Some(tray) = app.tray_by_id("main") {
            let _ = tray.set_title(if n > 0 { Some(n.to_string()) } else { None });
        }
    }
}

/// 托盘：左键单击打开主窗口；菜单里是「打开智忆」「退出」
pub fn setup_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let en = english();
    let open = MenuItem::with_id(app, "open", if en { "Open Mnemo" } else { "打开智忆" }, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", if en { "Quit" } else { "退出" }, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &PredefinedMenuItem::separator(app)?, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip(if en { "Mnemo" } else { "智忆" })
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// 应用菜单里「退出智忆」的 id：替换系统自带的 Quit，用鼠标点它照常立即退出
const QUIT_APP: &str = "quit-app";
/// 两次 ⌘Q 之间最多隔多久；和前端提示浮层的停留时间一致
const QUIT_CONFIRM_WINDOW: Duration = Duration::from_millis(2000);
/// 按住 ⌘Q 多久算长按退出；前端圆环转满一圈用的也是它
const QUIT_HOLD: Duration = Duration::from_millis(1000);

/// 应用菜单：照 Tauri 在 macOS 上的默认菜单搭（⌘W 仍是系统原生的关闭窗口），只把 Quit 换成自己的菜单项。
/// 键盘上的 ⌘Q 由 [`install_quit_guard`] 先截下来：按一次只提示，2 秒内再按一次或按住 1 秒才退出。
pub fn app_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    if cfg!(target_os = "windows") {
        return Menu::new(app);
    }
    if !cfg!(target_os = "macos") {
        return Menu::default(app);
    }
    let en = english();
    let pkg = app.package_info();
    let config = app.config();
    let about = tauri::menu::AboutMetadata {
        name: Some(pkg.name.clone()),
        version: Some(pkg.version.to_string()),
        copyright: config.bundle.copyright.clone(),
        authors: config.bundle.publisher.clone().map(|p| vec![p]),
        ..Default::default()
    };
    let quit = MenuItem::with_id(app, QUIT_APP, if en { "Quit Mnemo" } else { "退出智忆" }, true, Some("CmdOrCtrl+Q"))?;
    let app_menu = Submenu::with_items(
        app,
        pkg.name.clone(),
        true,
        &[
            &PredefinedMenuItem::about(app, None, Some(about))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::services(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    let file = Submenu::with_items(app, "File", true, &[&PredefinedMenuItem::close_window(app, None)?])?;
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    let view = Submenu::with_items(app, "View", true, &[&PredefinedMenuItem::fullscreen(app, None)?])?;
    let window = Submenu::with_id_and_items(
        app,
        tauri::menu::WINDOW_SUBMENU_ID,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::maximize(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, None)?,
        ],
    )?;
    let help = Submenu::with_id_and_items(app, tauri::menu::HELP_SUBMENU_ID, "Help", true, &[])?;
    Menu::with_items(app, &[&app_menu, &file, &edit, &view, &window, &help])
}

/// 菜单事件：用鼠标点「退出智忆」是明确的操作，直接退出（键盘 ⌘Q 已被 install_quit_guard 截走，到不了这里）
pub fn on_menu_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    if event.id().as_ref() == QUIT_APP {
        log::info!("菜单「退出智忆」：退出");
        app.exit(0);
    }
}

/// ⌘Q 的按键输入
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuitKey {
    /// 按下 ⌘Q；repeat = 按住不放时系统发的重复按键
    Down { repeat: bool },
    /// 松开 Q 或 ⌘
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuitAction {
    None,
    /// 第一次按：弹提示、开始转圆环
    Prompt,
    /// 没按满就松开了：圆环停下，提示改成「再按一次」
    Released,
    Quit,
}

#[derive(Debug, Default)]
struct QuitState {
    /// 最近一次（非重复）按下的时间，用来判定连按两次
    last_tap: Option<Instant>,
    /// 正在按住时，从哪一刻开始按的
    holding_since: Option<Instant>,
}

/// 连按两次或按住满 QUIT_HOLD 才退出；按住期间靠系统的按键重复推进（不按着就不会有重复按键，不会误退）
fn quit_step(state: &mut QuitState, key: QuitKey, now: Instant) -> QuitAction {
    match key {
        QuitKey::Down { repeat: false } => {
            if state.last_tap.is_some_and(|t| now.duration_since(t) <= QUIT_CONFIRM_WINDOW) {
                *state = QuitState::default();
                return QuitAction::Quit;
            }
            state.last_tap = Some(now);
            state.holding_since = Some(now);
            QuitAction::Prompt
        }
        QuitKey::Down { repeat: true } => match state.holding_since {
            Some(t) if now.duration_since(t) >= QUIT_HOLD => {
                *state = QuitState::default();
                QuitAction::Quit
            }
            _ => QuitAction::None,
        },
        QuitKey::Release => {
            if state.holding_since.take().is_some() {
                QuitAction::Released
            } else {
                QuitAction::None
            }
        }
    }
}

static QUIT_STATE: Mutex<QuitState> = Mutex::new(QuitState { last_tap: None, holding_since: None });

fn on_quit_key<R: Runtime>(app: &AppHandle<R>, key: QuitKey) {
    let action = quit_step(&mut QUIT_STATE.lock().unwrap_or_else(|e| e.into_inner()), key, Instant::now());
    match action {
        QuitAction::None => {}
        QuitAction::Quit => {
            log::info!("⌘Q 确认（连按两次或长按）：退出");
            app.exit(0);
        }
        QuitAction::Prompt => {
            // 提示画在主窗口里；窗口藏起来了（托盘模式）就先显示出来，否则用户看不到提示
            match app.get_webview_window(MAIN) {
                Some(window) => {
                    if !window.is_visible().unwrap_or(true) {
                        show_main(app);
                    }
                    let payload = serde_json::json!({
                        "holdMs": QUIT_HOLD.as_millis() as u64,
                        "windowMs": QUIT_CONFIRM_WINDOW.as_millis() as u64,
                    });
                    let sent = window.emit("quit-confirm", payload);
                    log::info!("⌘Q 第一次：提示再按一次或按住退出（{}）", if sent.is_ok() { "已通知窗口" } else { "通知窗口失败" });
                }
                None => {
                    // 没有窗口可提示，就别拦着用户
                    log::warn!("⌘Q：找不到主窗口，直接退出");
                    app.exit(0);
                }
            }
        }
        QuitAction::Released => {
            if let Some(window) = app.get_webview_window(MAIN) {
                let _ = window.emit("quit-hold-release", ());
            }
        }
    }
}

/// 在 AppKit 分发按键之前截下 ⌘Q（本地事件监视器先于菜单快捷键执行）：吞掉按键，交给 quit_step 判定。
/// 菜单快捷键拿不到「是不是按住不放的重复按键」「什么时候松开」，所以长按只能在这里做。必须在主线程调用（setup 里）。
#[cfg(target_os = "macos")]
pub fn install_quit_guard<R: Runtime>(app: &AppHandle<R>) {
    use block2::RcBlock;
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};
    use std::ptr::NonNull;

    let app = app.clone();
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit 传进来的事件在回调期间一直有效
        let ev = unsafe { event.as_ref() };
        let flags = ev.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
        let kind = ev.r#type();
        let is_q = || {
            matches!(kind, NSEventType::KeyDown | NSEventType::KeyUp)
                && ev.charactersIgnoringModifiers().is_some_and(|c| c.to_string().eq_ignore_ascii_case("q"))
        };
        if kind == NSEventType::KeyDown && is_q() {
            let only_cmd = flags.contains(NSEventModifierFlags::Command)
                && !flags.intersects(NSEventModifierFlags::Shift | NSEventModifierFlags::Control | NSEventModifierFlags::Option);
            if only_cmd {
                on_quit_key(&app, QuitKey::Down { repeat: ev.isARepeat() });
                return std::ptr::null_mut();
            }
        } else if (kind == NSEventType::KeyUp && is_q())
            || (kind == NSEventType::FlagsChanged && !flags.contains(NSEventModifierFlags::Command))
        {
            on_quit_key(&app, QuitKey::Release);
        }
        event.as_ptr()
    });
    let mask = NSEventMask::KeyDown | NSEventMask::KeyUp | NSEventMask::FlagsChanged;
    // SAFETY: 在主线程调用；监视器要活到程序退出，所以有意不移除
    match unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) } {
        Some(monitor) => std::mem::forget(monitor),
        None => log::warn!("⌘Q 监视器安装失败：⌘Q 会直接退出"),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install_quit_guard<R: Runtime>(_app: &AppHandle<R>) {}

/// 关闭主窗口时：开启了「最小化到托盘」就只隐藏窗口，否则正常退出
pub fn on_window_event<R: Runtime>(window: &tauri::Window<R>, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        if window.label() == MAIN && crate::settings::load().minimize_to_tray_on_close {
            api.prevent_close();
            let _ = window.hide();
        }
    }
}

/// 把开机自启开关同步到系统登录项；返回系统里的实际状态
pub fn apply_autostart<R: Runtime>(app: &AppHandle<R>, enabled: bool) -> Result<bool, String> {
    let launcher = app.autolaunch();
    let current = launcher.is_enabled().unwrap_or(false);
    if current != enabled {
        let result = if enabled { launcher.enable() } else { launcher.disable() };
        result.map_err(|e| format!("设置开机自启失败: {e}"))?;
    }
    launcher.is_enabled().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn double_tap_quits_within_the_window() {
        let t0 = Instant::now();
        let mut s = QuitState::default();
        assert_eq!(quit_step(&mut s, QuitKey::Down { repeat: false }, t0), QuitAction::Prompt, "第一次只提示");
        assert_eq!(quit_step(&mut s, QuitKey::Release, ms(t0, 100)), QuitAction::Released);
        assert_eq!(quit_step(&mut s, QuitKey::Down { repeat: false }, ms(t0, 800)), QuitAction::Quit, "2 秒内第二次退出");
        // 超过 2 秒算新的第一次
        let mut slow = QuitState::default();
        quit_step(&mut slow, QuitKey::Down { repeat: false }, t0);
        quit_step(&mut slow, QuitKey::Release, ms(t0, 100));
        assert_eq!(quit_step(&mut slow, QuitKey::Down { repeat: false }, ms(t0, 2500)), QuitAction::Prompt);
        // 按住 ⌘ 不放、连点两下 Q（中间只松开 Q）也算
        let mut cmd_held = QuitState::default();
        quit_step(&mut cmd_held, QuitKey::Down { repeat: false }, t0);
        assert_eq!(quit_step(&mut cmd_held, QuitKey::Down { repeat: false }, ms(t0, 300)), QuitAction::Quit);
    }

    #[test]
    fn holding_quits_only_after_the_hold_time() {
        let t0 = Instant::now();
        let mut s = QuitState::default();
        assert_eq!(quit_step(&mut s, QuitKey::Down { repeat: false }, t0), QuitAction::Prompt);
        assert_eq!(quit_step(&mut s, QuitKey::Down { repeat: true }, ms(t0, 400)), QuitAction::None, "还没按够");
        assert_eq!(quit_step(&mut s, QuitKey::Down { repeat: true }, ms(t0, 900)), QuitAction::None);
        assert_eq!(quit_step(&mut s, QuitKey::Down { repeat: true }, ms(t0, 1010)), QuitAction::Quit, "按满 1 秒退出");
    }

    #[test]
    fn releasing_early_does_not_quit() {
        let t0 = Instant::now();
        let mut s = QuitState::default();
        quit_step(&mut s, QuitKey::Down { repeat: false }, t0);
        assert_eq!(quit_step(&mut s, QuitKey::Release, ms(t0, 600)), QuitAction::Released);
        // 松开后不会再有重复按键；就算来了一个迟到的重复，也不该退出
        assert_eq!(quit_step(&mut s, QuitKey::Down { repeat: true }, ms(t0, 1500)), QuitAction::None);
        assert_eq!(quit_step(&mut s, QuitKey::Release, ms(t0, 1600)), QuitAction::None, "重复松开不再通知");
        // 平时按 ⌘ 之类触发的松开，在没提示时什么都不做
        let mut idle = QuitState::default();
        assert_eq!(quit_step(&mut idle, QuitKey::Release, t0), QuitAction::None);
        assert_eq!(quit_step(&mut idle, QuitKey::Down { repeat: true }, t0), QuitAction::None);
    }
}
