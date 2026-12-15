//! 应用诊断日志：写到数据目录的 `logs/<程序名>.log`。
//!
//! - 开关和级别在设置里（`diagnostics`），改了立即生效；
//! - 智忆自己的日志按所选级别记，第三方库（tauri、ureq…）只记警告和错误，避免刷屏；
//! - 单个文件超过 5 MB 轮转，保留 `.1`、`.2` 两个旧文件；
//! - 程序崩溃（panic）也记一条，带位置。

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use log::{Level, LevelFilter, Log, Metadata, Record};
use serde::{Deserialize, Serialize};

const MAX_BYTES: u64 = 5 * 1024 * 1024;
const KEEP: usize = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DiagnosticsSettings {
    pub enabled: bool,
    /// error / warn / info / debug / trace
    pub level: String,
}

impl Default for DiagnosticsSettings {
    fn default() -> Self {
        DiagnosticsSettings { enabled: true, level: "info".into() }
    }
}

impl DiagnosticsSettings {
    pub fn sanitized(mut self) -> Self {
        if !matches!(self.level.as_str(), "error" | "warn" | "info" | "debug" | "trace") {
            self.level = "info".into();
        }
        self
    }

    fn filter(&self) -> LevelFilter {
        if !self.enabled {
            return LevelFilter::Off;
        }
        match self.level.as_str() {
            "error" => LevelFilter::Error,
            "warn" => LevelFilter::Warn,
            "debug" => LevelFilter::Debug,
            "trace" => LevelFilter::Trace,
            _ => LevelFilter::Info,
        }
    }
}

struct FileLogger {
    name: &'static str,
    /// 启动时定下的日志目录（数据目录在进程运行期间不变；写日志时不再去算，免得和取目录时的日志互相等锁）
    dir: PathBuf,
    file: Mutex<Option<File>>,
}

static LOGGER: OnceLock<FileLogger> = OnceLock::new();

pub fn log_dir() -> PathBuf {
    LOGGER.get().map(|l| l.dir.clone()).unwrap_or_else(|| crate::config::get_app_config_dir().join("logs"))
}

/// 当前程序的日志文件
pub fn log_path() -> PathBuf {
    log_dir().join(format!("{}.log", LOGGER.get().map(|l| l.name).unwrap_or("mnemo")))
}

impl FileLogger {
    fn open(&self) -> Option<File> {
        let _ = fs::create_dir_all(&self.dir);
        OpenOptions::new().create(true).append(true).open(self.dir.join(format!("{}.log", self.name))).ok()
    }

    /// 超过大小就轮转：name.log → name.log.1 → name.log.2
    fn rotate_if_needed(&self, file: &mut Option<File>) {
        let Some(f) = file.as_ref() else { return };
        if f.metadata().map(|m| m.len()).unwrap_or(0) < MAX_BYTES {
            return;
        }
        let base = self.dir.join(format!("{}.log", self.name));
        for i in (1..KEEP).rev() {
            let _ = fs::rename(format!("{}.{i}", base.display()), format!("{}.{}", base.display(), i + 1));
        }
        let _ = fs::rename(&base, format!("{}.1", base.display()));
        *file = self.open();
    }
}

impl Log for FileLogger {
    fn enabled(&self, meta: &Metadata) -> bool {
        // 第三方库只记警告以上
        meta.level() <= log::max_level() && (meta.target().starts_with("mnemo") || meta.level() <= Level::Warn)
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "{} {:<5} [{}] {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            record.level(),
            record.target(),
            record.args()
        );
        let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = self.open();
        }
        self.rotate_if_needed(&mut guard);
        if let Some(f) = guard.as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
        if cfg!(debug_assertions) && record.level() <= Level::Warn {
            eprint!("{line}");
        }
    }

    fn flush(&self) {
        if let Some(f) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = f.flush();
        }
    }
}

/// 启动时调用一次（智忆本体、mnemo-mcp、devbridge 各自的日志文件名不同）
pub fn init(name: &'static str) {
    let dir = crate::config::get_app_config_dir().join("logs");
    let logger = LOGGER.get_or_init(|| FileLogger { name, dir, file: Mutex::new(None) });
    if log::set_logger(logger).is_ok() {
        apply();
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let location = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_default();
            log::error!(target: "mnemo::panic", "程序崩溃：{message}（{location}）");
            log::logger().flush();
            default_hook(info);
        }));
        log::info!(
            target: "mnemo",
            "{name} {} 启动 · {} {} · 数据目录 {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            crate::config::get_app_config_dir().display()
        );
    }
}

/// 设置改了以后调用：按开关和级别生效
pub fn apply() {
    log::set_max_level(crate::settings::load().diagnostics.filter());
}

/// 日志文件最后 `lines` 行（只读文件尾部，大文件也快）
pub fn tail(lines: usize) -> Vec<String> {
    let Ok(mut file) = File::open(log_path()) else { return Vec::new() };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(256 * 1024);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut all: Vec<String> = BufReader::new(file).lines().map_while(Result::ok).collect();
    if start > 0 && !all.is_empty() {
        all.remove(0); // 第一行可能被截断
    }
    let skip = all.len().saturating_sub(lines);
    all.split_off(skip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_tails() {
        let dir = tempfile::tempdir().unwrap();
        let logger = FileLogger { name: "t", dir: dir.path().to_path_buf(), file: Mutex::new(None) };
        let mut f = logger.open();
        f.as_mut().unwrap().write_all(&vec![b'x'; MAX_BYTES as usize + 1]).unwrap();
        logger.rotate_if_needed(&mut f);
        f.as_mut().unwrap().write_all(b"after\n").unwrap();
        logger.rotate_if_needed(&mut f);
        assert!(dir.path().join("t.log.1").exists(), "超过 5 MB 轮转");
        assert_eq!(fs::read_to_string(dir.path().join("t.log")).unwrap(), "after\n");
    }

    #[test]
    fn levels_and_switch() {
        assert_eq!(DiagnosticsSettings::default().filter(), LevelFilter::Info);
        assert_eq!(DiagnosticsSettings { enabled: false, level: "debug".into() }.filter(), LevelFilter::Off);
        assert_eq!(DiagnosticsSettings { enabled: true, level: "bogus".into() }.sanitized().level, "info");
    }
}

