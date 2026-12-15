// 发布版在 Windows 上不弹出命令行窗口
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    mnemo_lib::run()
}
