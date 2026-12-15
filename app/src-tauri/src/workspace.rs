//! 项目归并：把会话的工作目录归到「项目」下。
//!
//! 规则（只读文件系统，不执行 git 命令）：
//! 1. 从工作目录向上找 `.git`：是目录则该层为仓库根；是文件（`gitdir: …/.git/worktrees/x`）
//!    则为 git worktree，主仓库是 gitdir 指向的 `.git` 的上一层。
//! 2. 主仓库 `.git/config` 里有 `remote "origin"` 时，以规范化后的远端地址作为项目标识，
//!    同一仓库的多个克隆、worktree 归为一个项目。
//! 3. 不在 git 仓库里的目录，自身就是一个项目。

use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    /// 项目标识：远端地址或主仓库路径
    pub project_id: String,
    /// 项目显示名：仓库名或目录名
    pub project_name: String,
    /// 远端地址（规范化为 host/owner/repo）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// 工作目录显示名（目录名；worktree 用 worktree 名）
    pub workspace_name: String,
    /// 归属依据：`repository` 仓库远端 / `worktree` Git worktree / `git` 本地仓库 / `directory` 普通目录
    pub basis: &'static str,
    /// 目录当前是否还存在
    pub exists: bool,
}

/// 批量解析，同一目录只算一次
pub fn resolve_all(dirs: impl IntoIterator<Item = String>) -> HashMap<String, WorkspaceInfo> {
    let mut out = HashMap::new();
    for dir in dirs {
        if !out.contains_key(&dir) {
            let info = resolve(&dir);
            out.insert(dir, info);
        }
    }
    out
}

pub fn resolve(dir: &str) -> WorkspaceInfo {
    let path = Path::new(dir);
    let exists = path.is_dir();
    let folder = display_name(path);

    let Some((repo_root, worktree)) = find_repository(path) else {
        return WorkspaceInfo {
            project_id: dir.to_string(),
            project_name: folder.clone(),
            repository: None,
            workspace_name: folder,
            basis: "directory",
            exists,
        };
    };

    let repository = read_origin(&repo_root.join(".git").join("config"));
    let project_name = repository
        .as_deref()
        .and_then(|url| url.rsplit('/').next())
        .map(str::to_string)
        .unwrap_or_else(|| display_name(&repo_root));
    let project_id = repository
        .clone()
        .unwrap_or_else(|| repo_root.to_string_lossy().into_owned());
    let basis = match (&worktree, &repository) {
        (Some(_), _) => "worktree",
        (None, Some(_)) => "repository",
        (None, None) => "git",
    };
    WorkspaceInfo {
        project_id,
        project_name,
        repository,
        workspace_name: folder,
        basis,
        exists,
    }
}

fn display_name(path: &Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if path == home {
            return "主目录".to_string();
        }
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// 目录所在的主仓库根目录（worktree 归到主仓库）；不在 git 仓库里返回 None
pub fn main_root(dir: &str) -> Option<PathBuf> {
    find_repository(Path::new(dir)).map(|(root, _)| root)
}

/// 返回（主仓库根目录，worktree 名）。最多向上 40 层，避免异常路径死循环。
fn find_repository(start: &Path) -> Option<(PathBuf, Option<String>)> {
    let mut current = Some(start);
    for _ in 0..40 {
        let dir = current?;
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some((dir.to_path_buf(), None));
        }
        if dot_git.is_file() {
            return worktree_main_repo(&dot_git).or(Some((dir.to_path_buf(), None)));
        }
        current = dir.parent();
    }
    None
}

/// `.git` 文件内容形如 `gitdir: /repo/.git/worktrees/feature`
fn worktree_main_repo(dot_git_file: &Path) -> Option<(PathBuf, Option<String>)> {
    let text = std::fs::read_to_string(dot_git_file).ok()?;
    let gitdir = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?.trim();
    let gitdir = {
        let p = PathBuf::from(gitdir);
        if p.is_absolute() {
            p
        } else {
            dot_git_file.parent()?.join(p)
        }
    };
    let worktree_name = gitdir.file_name()?.to_string_lossy().into_owned();
    // …/.git/worktrees/<name> → …/.git → 主仓库根
    let worktrees = gitdir.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    let main_git = worktrees.parent()?;
    Some((main_git.parent()?.to_path_buf(), Some(worktree_name)))
}

/// 读 `[remote "origin"] url = …`，规范化为 `host/owner/repo`
fn read_origin(config: &Path) -> Option<String> {
    let text = std::fs::read_to_string(config).ok()?;
    let mut in_origin = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_origin = line == "[remote \"origin\"]";
            continue;
        }
        if in_origin {
            if let Some(url) = line.strip_prefix("url").map(str::trim_start) {
                if let Some(url) = url.strip_prefix('=') {
                    return normalize_remote(url.trim());
                }
            }
        }
    }
    None
}

/// `git@github.com:a/b.git`、`https://user@github.com/a/b.git` → `github.com/a/b`
fn normalize_remote(url: &str) -> Option<String> {
    let url = url.trim_end_matches('/').trim_end_matches(".git");
    let rest = if let Some((_, rest)) = url.split_once("://") {
        rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(rest).to_string()
    } else if let Some((user_host, path)) = url.split_once(':') {
        // scp 风格：git@host:owner/repo
        let host = user_host.rsplit_once('@').map(|(_, h)| h).unwrap_or(user_host);
        format!("{host}/{path}")
    } else {
        return None;
    };
    // 去掉端口
    let rest = match rest.split_once('/') {
        Some((host, path)) => format!("{}/{}", host.split(':').next().unwrap_or(host), path),
        None => rest,
    };
    Some(rest.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn normalizes_common_remote_forms() {
        assert_eq!(normalize_remote("git@github.com:Foo/Bar.git").as_deref(), Some("github.com/foo/bar"));
        assert_eq!(
            normalize_remote("https://user@github.com/foo/bar.git").as_deref(),
            Some("github.com/foo/bar")
        );
        assert_eq!(
            normalize_remote("ssh://git@gitlab.example.com:2222/team/app").as_deref(),
            Some("gitlab.example.com/team/app")
        );
        assert_eq!(normalize_remote("/local/path"), None);
    }

    #[test]
    fn worktree_and_main_checkout_share_one_project() {
        let temp = tempdir().unwrap();
        let repo = temp.path().join("opsmind");
        std::fs::create_dir_all(repo.join(".git/worktrees/retry")).unwrap();
        std::fs::write(
            repo.join(".git/config"),
            "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = git@github.com:example/opsmind.git\n",
        )
        .unwrap();
        let worktree = repo.join(".claude/worktrees/retry");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/retry").display()),
        )
        .unwrap();
        let sub = repo.join("src/app");
        std::fs::create_dir_all(&sub).unwrap();

        let main = resolve(&sub.to_string_lossy());
        let wt = resolve(&worktree.to_string_lossy());
        assert_eq!(main.project_id, "github.com/example/opsmind");
        assert_eq!(main.basis, "repository");
        assert_eq!(wt.project_id, main.project_id);
        assert_eq!(wt.basis, "worktree");
        assert_eq!(wt.project_name, "opsmind");
        assert_eq!(wt.workspace_name, "retry");
    }

    #[test]
    fn plain_directory_is_its_own_project() {
        let temp = tempdir().unwrap();
        let dir = temp.path().join("notes");
        std::fs::create_dir_all(&dir).unwrap();
        let info = resolve(&dir.to_string_lossy());
        assert_eq!(info.basis, "directory");
        assert_eq!(info.project_name, "notes");
        assert!(info.exists);
    }
}
