import { useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import { toast } from "sonner";
import { Minus, Square, X } from "lucide-react";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { DRAG_REGION_ATTR, isWindowsDesktop } from "@/lib/platform";

/** Windows 的原生菜单栏不跟随应用主题，因此在窗口内绘制。 */
export function WindowsTitleBar({ onAbout, children }: { onAbout: () => void; children: ReactNode }) {
  const { i18n } = useTranslation();
  const focused = useRef<HTMLElement | null>(null);
  if (!isWindowsDesktop()) return null;
  const zh = i18n.resolvedLanguage === "zh";
  const win = getCurrentWindow();
  const run = (action: Promise<unknown>) => {
    void action.catch((error: unknown) => {
      console.error("Window action failed:", error);
      toast.error(zh ? "操作失败，请重试" : "Action failed. Please try again.");
    });
  };
  const edit = (command: string) => {
    focused.current?.focus();
    document.execCommand(command);
  };
  const paste = async () => {
    const text = await readText();
    focused.current?.focus();
    if (!document.execCommand("insertText", false, text)) throw new Error("Paste failed");
  };
  const menus = [
    { label: zh ? "文件" : "File", items: [
      { label: zh ? "关闭窗口" : "Close window", action: () => run(win.close()) },
      { label: zh ? "退出" : "Quit", action: () => run(invoke("quit_application")) },
    ] },
    { label: zh ? "编辑" : "Edit", items: [
      { label: zh ? "撤销" : "Undo", action: () => edit("undo") },
      { label: zh ? "重做" : "Redo", action: () => edit("redo") },
      { label: zh ? "剪切" : "Cut", action: () => edit("cut") },
      { label: zh ? "复制" : "Copy", action: () => edit("copy") },
      { label: zh ? "粘贴" : "Paste", action: () => run(paste()) },
      { label: zh ? "全选" : "Select all", action: () => edit("selectAll") },
    ] },
    { label: zh ? "视图" : "View", items: [
      { label: zh ? "最小化" : "Minimize", action: () => run(win.minimize()) },
      { label: zh ? "最大化 / 还原" : "Maximize / Restore", action: () => run(win.toggleMaximize()) },
      { label: zh ? "关闭窗口" : "Close window", action: () => run(win.close()) },
    ] },
    { label: zh ? "帮助" : "Help", items: [{ label: zh ? "关于智忆" : "About Mnemo", action: onAbout }] },
  ];
  return (
    <div className="relative flex h-9 shrink-0 select-none items-center border-b border-border bg-sidebar text-fg-2" {...DRAG_REGION_ATTR}>
      <div className="pl-2">{children}</div>
      <div
        className="flex items-center px-2"
        onPointerDownCapture={() => { focused.current = document.activeElement as HTMLElement | null; }}
        onFocusCapture={(event) => {
          if (event.relatedTarget instanceof HTMLElement && !event.currentTarget.contains(event.relatedTarget)) {
            focused.current = event.relatedTarget;
          }
        }}
      >
        {menus.map((menu) => (
          <DropdownMenu key={menu.label}>
            <DropdownMenuTrigger className="rounded px-3 py-1 text-[13px] outline-none hover:bg-subtle hover:text-fg-1 data-[state=open]:bg-subtle">
              {menu.label}
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" sideOffset={4} onCloseAutoFocus={(event) => {
              if (menu.label === (zh ? "编辑" : "Edit") && focused.current?.isConnected) {
                event.preventDefault();
                focused.current.focus();
              }
            }}>
              {menu.items.map((item) => <DropdownMenuItem key={item.label} onSelect={item.action}>{item.label}</DropdownMenuItem>)}
            </DropdownMenuContent>
          </DropdownMenu>
        ))}
      </div>
      <div className="h-full flex-1" {...DRAG_REGION_ATTR} />
      <div className="flex h-full items-stretch">
        <button className="flex w-[46px] items-center justify-center hover:bg-subtle hover:text-fg-1" aria-label={zh ? "最小化" : "Minimize"} onClick={() => run(win.minimize())}><Minus size={15} strokeWidth={1.3} /></button>
        <button className="flex w-[46px] items-center justify-center hover:bg-subtle hover:text-fg-1" aria-label={zh ? "最大化或还原" : "Maximize or restore"} onClick={() => run(win.toggleMaximize())}><Square size={11} strokeWidth={1.2} /></button>
        <button className="flex w-[46px] items-center justify-center hover:bg-[#c42b1c] hover:text-white" aria-label={zh ? "关闭" : "Close"} onClick={() => run(win.close())}><X size={16} strokeWidth={1.3} /></button>
      </div>
    </div>
  );
}
