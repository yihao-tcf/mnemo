// 设置 → 数据：存储位置、各项大小、换位置（可选迁移）、诊断日志（后端 src-tauri/src/data_store.rs、diag_log.rs）
import { invoke } from "@tauri-apps/api/core";

export interface DataEntry {
  key: "settings" | "journal" | "index" | "vectors" | "sessionIndex" | "usage" | "token" | "logs";
  file: string;
  path: string;
  exists: boolean;
  size: number;
  rebuildable: boolean;
}

export interface DataInfo {
  /** 本次运行用的目录 */
  current: string;
  /** 重启后会用的目录 */
  next: string;
  default: string;
  pendingRestart: boolean;
  /** 环境变量 MNEMO_DATA_DIR 指定时，设置里改不了 */
  envOverride?: string | null;
  entries: DataEntry[];
  total: number;
  log: { path: string; dir: string; size: number };
}

const dataCall = <T>(action: string, args?: unknown) => invoke<T>("data_call", { action, args });

export const dataApi = {
  info: () => dataCall<DataInfo>("info"),
  /** dir 为空 = 恢复默认；migrate 时把当前数据复制过去。重启后生效 */
  setLocation: (dir: string | null, migrate: boolean) => dataCall<DataInfo>("setLocation", { dir, migrate }),
  logTail: (lines = 200) => dataCall<{ lines: string[]; path: string }>("logTail", { lines }),
  reveal: (path: string) => invoke<boolean>("reveal_data_path", { path }),
  restart: () => invoke<void>("restart_app"),
};

export const formatBytes = (n: number) =>
  n >= 1024 ** 3 ? `${(n / 1024 ** 3).toFixed(1)} GB` : n >= 1024 ** 2 ? `${(n / 1024 ** 2).toFixed(1)} MB` : n >= 1024 ? `${Math.round(n / 1024)} KB` : `${n} B`;
