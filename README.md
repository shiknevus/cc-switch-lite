# CC Switch Lite (用量统计轻量版)

轻量化、低占用的 AI 编程工具用量与费用统计助手。专注于从本机主流 AI 编程助手中自动同步、解析和统计 Token 用量、请求延迟、成功率及费用开销。

本次用量模块同步至 [CC Switch 4.0.64 的 main 分支快照](https://github.com/farion1231/cc-switch/commit/0a1f5d2cf18e2622f670500fe18c7ee8a869c785)。Lite 保留悬浮条、托盘与独立设置，仅从本机读取会话用量。自定义客户端目录和 WSL 路径的识别范围可能与完整版不同。

## 核心功能

- 支持 17 种客户端，包括 Claude Code、Codex、Gemini CLI、Grok Build、OpenCode、Pi、MiniMax Code、Kimi Code、DeepSeek Harness、Antigravity、Oh My Pi、Copilot CLI、WorkBuddy、CodeBuddy（IDE 和 CLI）、ZCode、Qoder CLI 和 Step Code。
- **增量同步**支持 Codex 压缩日志和分支会话，兼容旧版 Lite 的 DeepSeek Harness、Antigravity 同步记录。
- **用量看板**可按费用、Token、缓存命中率和请求数联动查看趋势和热力图。模型和供应商表格支持按列排序。
- **请求明细**支持按客户端、供应商、模型、状态码及时间段筛选，可查看日志提供的推理强度、缓存和计费档位。
- **费用估算**支持 Codex 快速模式与长上下文、DeepSeek 分时定价。可手动配置模型价格、从 models.dev 同步价格、设置显示币种与汇率。
- **悬浮条**可切换全部、今日和本次用量，再次点击“本次”可重置统计起点。
- 支持简体中文、繁體中文、English、日本語以及深色、浅色和系统主题。
- **关窗后台常驻**：关闭主窗口后留在系统托盘继续后台同步用量；**左键单击**托盘图标唤回主窗口，**右键单击**打开菜单（显示主窗口 / 立即同步用量 / 退出）；再次启动自动唤回已有窗口（单实例保护）。可在「设置 → 窗口行为」里关掉，改为关窗直接退出。
- **开机自启 + 静默启动**：可在「设置 → 窗口行为」开启随系统启动自动运行；勾选「静默启动」后开机时只驻留托盘、不弹主窗口，手动启动则始终正常显示窗口，不受静默设置影响。

---

## 🚀 相比完整版 CC Switch 的轻量化裁剪

| 模块 | CC Switch 完整版 | CC Switch Lite (轻量版) |
| :--- | :---: | :---: |
| **用量与费用统计看板** | ✅ | ✅ |
| **AI 编程工具日志自动同步** | ✅ | ✅ |
| **模型价格表及 models.dev 同步** | ✅ | ✅ |
| **开机自启 + 静默启动** | ✅ | ✅ |
| **本地 HTTP 代理服务 (Axum/Hyper)** | ✅ (占用较多内存/网络端口) | ❌ 彻底移除 |
| **供应商配置与热切换** | ✅ | ❌ 彻底移除 |
| **MCP 服务器管理与同步** | ✅ | ❌ 彻底移除 |
| **Prompt 预设与注入管理** | ✅ | ❌ 彻底移除 |
| **Skill 技能包管理** | ✅ | ❌ 彻底移除 |
| **会话历史阅读器与断点恢复** | ✅ | ❌ 彻底移除 |
| **第三方统一登录/OAuth 授权中心** | ✅ | ❌ 彻底移除 |


> **数据位置**　Lite 版启动时会自动优先连接已有的 `~/.cc-switch/cc-switch.db`（若存在），完整继承既有历史用量与定价配置；若未安装过完整版，则保存在独立目录 `~/.cc-switch-lite/cc-switch.db`。

首次升级或重建历史用量前，建议关闭两个版本并备份已有的数据库目录。重建依赖本机仍保留的会话日志。

---

## 🛠️ 技术栈与依赖架构

- **前端**：
  - React 18 + TypeScript + Vite 7
  - TailwindCSS + Radix UI
  - Recharts (高交互图表)
  - i18next (多语言)
- **后端**：
  - Tauri v2 (极轻量系统 WebView)
  - Rust（本次使用 1.95.0 验证）
  - Rusqlite (内置嵌入式 SQLite，支持 WAL 与高速聚合)

---

## 📦 开发与构建

### 1. 安装前端依赖
```bash
pnpm install
```

### 2. 编译并运行开发模式
```bash
pnpm tauri dev
```

### 3. 类型检查与前端编译
```bash
pnpm run typecheck
pnpm run build:renderer
```

### 4. 运行后端单元测试 (自动化测试)
```bash
cd src-tauri
cargo test --lib
```

### 5. 构建正式发布包
```bash
pnpm tauri build
```
编译产物将输出在 `src-tauri/target/release/bundle/` 目录下。
