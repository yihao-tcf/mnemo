# 智忆 · Agent 记忆桌面原型

这是已发布到 Sites 的单文件交互原型，使用示例数据。页面没有连接真实会话目录、云端记忆库或模型服务。

## 编辑原型

`prototype.html` 是可编辑的页面原件，包含页面结构、样式、交互和示例数据。Claude 桌面客户端可以在获得这个目录的本地文件访问权限后编辑它。

修改后在本目录执行：

```sh
node scripts/build.mjs
```

构建会生成 `dist/index.html`，把原件放入全尺寸沙盒 iframe；保留既有 CSP 和 `sandbox="allow-scripts"`。不需要安装依赖。浏览器打开原件可本地预览。

## 发布到同一站点

`.openai/hosting.json` 保存站点身份。请让支持 Sites 的 Codex 基于该文件更新已有站点，继续执行源码同步、打包与部署。构建本地文件本身不会自动更新公网网站。

公网访问允许查看和操作原型；修改源码及部署需要单独的本地文件和 Sites 权限。发布链接不会授予源码写权限。沙盒中的演示状态随页面会话存在，原型不会把个人本地浏览器的数据同步到公网。

## Edit and publish

Edit `prototype.html`, run `node scripts/build.mjs`, then use a Sites-capable Codex session to publish the existing project identified by `.openai/hosting.json`. No dependency installation is required. The public preview does not grant source-write or deployment permissions.
