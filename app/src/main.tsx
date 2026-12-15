// 必须最先加载：浏览器预览时替代 Tauri（生产构建里不生效）
import "./dev/tauriShim";
import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { TooltipProvider } from "@/components/ui/tooltip";
import { Toaster } from "@/components/ui/sonner";
import { QuitHint } from "@/components/shell/QuitHint";
import { isMac } from "@/lib/platform";
import "./i18n";
import "./styles/ccswitch.css";
import App from "./App";
import { MODELS_DEV_SYNC_CONFIG_QUERY_KEY, syncModelsDevPricingOnStartup } from "./lib/modelsDevAutoSync";

// macOS 的拖动区域样式依赖 body.is-mac
if (isMac()) document.body.classList.add("is-mac");

// 会话内容只读：不需要重试和窗口聚焦刷新；全部走本地 Tauri IPC，断网时也不能暂停查询
const queryClient = new QueryClient({
  defaultOptions: {
    queries: { retry: false, refetchOnWindowFocus: false, networkMode: "always" },
    mutations: { networkMode: "always" },
  },
});

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <TooltipProvider delayDuration={300}>
        <App />
        <Toaster />
        <QuitHint />
      </TooltipProvider>
    </QueryClientProvider>
  </React.StrictMode>,
);

// 用量统计：启动时按 models.dev 自动同步所选模型的价格（最多每 6 小时一次）
void syncModelsDevPricingOnStartup()
  .then((result) => {
    if (!result.skipped) {
      return Promise.all([
        queryClient.invalidateQueries({ queryKey: ["usage"] }),
        queryClient.invalidateQueries({ queryKey: MODELS_DEV_SYNC_CONFIG_QUERY_KEY }),
      ]);
    }
  })
  .catch((error) => {
    // 离线或 models.dev 暂时不可用不应阻塞应用启动
    console.warn("[mnemo] models.dev 定价同步失败", error);
    void queryClient.invalidateQueries({ queryKey: MODELS_DEV_SYNC_CONFIG_QUERY_KEY });
  });
