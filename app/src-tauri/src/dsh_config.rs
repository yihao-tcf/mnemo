//! DeepSeek Harness 目录

#[allow(unused_imports)]
pub(crate) use crate::ccx::dsh::*;
use std::path::PathBuf;

/// DeepSeek Harness 目录：设置里指定的 → `DSH_HOME` → 有会话的正式版 / Beta → 正式版
pub(crate) fn data_dir() -> PathBuf {
    crate::settings::override_dir("dsh").unwrap_or_else(default_data_dir)
}

pub(crate) fn default_data_dir() -> PathBuf {
    std::env::var_os("DSH_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| preferred_root(&crate::config::get_home_dir()))
}

fn preferred_root(home: &std::path::Path) -> PathBuf {
    let stable = home.join(".dsh");
    let beta = home.join(".dsh-beta");
    if !stable.join("sessions").is_dir()
        && (beta.join("sessions").is_dir() || (!stable.exists() && beta.is_dir()))
    {
        beta
    } else {
        stable
    }
}

#[test]
fn dsh_beta_fallback_respects_stable_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    std::fs::create_dir_all(home.join(".dsh/profiles")).unwrap();
    std::fs::create_dir_all(home.join(".dsh-beta/sessions")).unwrap();
    assert_eq!(preferred_root(home), home.join(".dsh-beta"));
    std::fs::create_dir(home.join(".dsh/sessions")).unwrap();
    assert_eq!(preferred_root(home), home.join(".dsh"));
}
