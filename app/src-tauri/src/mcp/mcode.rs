use super::json_file::JsonMcpFile;
use crate::app_config::AppType;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::Value;
use std::sync::Mutex;

static FILE: JsonMcpFile = JsonMcpFile {
    label: "MCode",
    import_label: "MiniMax Code",
    app: AppType::Mcode,
    path: || crate::mcode_config::data_dir().join("mcp.json"),
    transport_key: false,
    lock: Mutex::new(()),
};

pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    FILE.sync(id, spec)
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    FILE.sync_and_commit(id, spec, commit)
}

pub fn import(state: &AppState) -> Result<usize, AppError> {
    FILE.import(state)
}

