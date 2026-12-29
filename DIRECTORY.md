# 仓库目录

| 位置 | 职责 |
| --- | --- |
| `Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、`deny.toml` | 独立构建、依赖和审查规则 |
| `src/main.rs`、`config.rs`、`app.rs` | 命令行、配置、路由、HTTP 与 TLS、代理信任和停机 |
| `src/schema.sql`、`v2.sql`、`v3.sql`、`store.rs` | SQLite 初始化、v1 和 v2 至 v3 的显式迁移、事务、数据目录、站点设置和独占锁 |
| `src/auth.rs`、`admin.rs` | 管理员、项目、会话、项目 Key、概览与设置 |
| `src/releases.rs` | 管理后台与发布 API 共享的清单、暂存、校验、提交和下架 |
| `src/platform.rs` | 文件名平台推断、规范名称校验与发布字段解析 |
| `src/filters.rs`、`verify_platform.rs` | 按平台筛选指针与固定版本清单、预签名和离线校验 |
| `src/public.rs`、`download.rs` | 公开目录、签名元数据查询、直链、Range、限流和统计 |
| `src/versions.rs`、`quota.rs`、`signing.rs` | 版本分类、指针、配额、签名和镜像校验 |
| `src/ops.rs` | 在线清理过期批次和残留文件 |
| `web/public/`、`web/admin/` | 内嵌的下载站和管理后台 |
| `action.yml`、`action/publish.cjs` | GitHub Action 入口与无第三方依赖的 Node 24 发布客户端 |
| [Codex 接入指南](docs/DN7-Distribution-Integration.md) | GitHub Actions 自动发布、平台查询、下载与签名校验 |
| `deploy/`、`Dockerfile` | 配置、systemd、nginx、容器及示例工作流 |
| `tests/`、`scripts/`、`.github/workflows/` | 启动、发布、崩溃重试、限流、浏览器和 CI 验收 |

运行数据由 `server.data_dir` 指定。`distribution.sqlite3` 保存索引和身份信息，`uploads/`、`staging/`、`releases/` 分别保存临时上传、待提交文件和发布文件。`signing.key` 保存站点签名私钥。公开路径通过内存快照解析。请勿手工改动内部文件或把数据目录设为静态网站根目录。
