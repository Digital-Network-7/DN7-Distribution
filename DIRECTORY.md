# 仓库目录

| 位置 | 职责 |
| --- | --- |
| `Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、`deny.toml` | 独立构建、依赖和审查规则 |
| `src/main.rs`、`config.rs`、`app.rs` | 命令行、配置、路由、HTTP 与 TLS、代理信任和停机 |
| `src/diagnostics.rs`、`.github/ISSUE_TEMPLATE/bug_report.yml` | Rust panic 位置记录与错误反馈表单 |
| `src/schema.sql`、`v2.sql`、`v3.sql`、`v4.sql`、`v0.1.11.sql`、`store.rs` | SQLite 初始化、从旧 v1–v4 迁移至软件版本标签、事务、数据目录、站点设置和独占锁 |
| `src/auth.rs`、`admin.rs` | 管理员、项目、会话、项目 Key、概览与设置 |
| `src/oidc/` | DN7 ID 登录、实时内省、系统管理员和身份组授权、加密会话、正式及调试退出、签名事件与补拉 |
| `src/releases.rs` | 管理后台与发布 API 共享的清单、暂存、校验、提交和下架 |
| `src/platform.rs` | 文件名平台推断、规范名称校验与发布字段解析 |
| `src/filters.rs`、`verify_platform.rs` | 平台查询内存索引、安装包摘要比对与镜像文件验签 |
| `src/public.rs`、`download.rs` | 公开目录、版本与文件查询、直链、Range、限流和统计 |
| `src/versions.rs`、`quota.rs`、`signing.rs` | 版本分类、指针、配额、逐文件签名和旧清单迁移校验 |
| `src/ops.rs` | 在线清理过期批次和残留文件 |
| `build.rs`、`src/assets.rs` | 构建时生成资源哈希和 gzip 副本，按浏览器支持的编码返回静态资源 |
| `web/public/` | 内嵌下载站及 `/docs` 接口文档，`docs.js` 提供搜索、复制和公开版本查询 |
| `web/admin/` | 管理后台，`signin.html`、`signin.js` 负责正式站静默登录与弹窗，`identity.js` 管理实时会话、退出确认和选组，`model.js` 处理项目筛选、排序和分页 |
| `action.yml`、`action/publish.cjs`、`scripts/sync-release.cjs` | GitHub Action、Node 24 发布客户端与本站 Release 同步，发布后逐个验证文件签名 |
| [Codex 接入指南](docs/DN7-Distribution-Integration.md) | GitHub Actions 自动发布、平台查询、下载与签名校验 |
| `deploy/`、`Dockerfile` | 配置、systemd、nginx、容器及示例工作流 |
| `src/oidc/tests.rs`、`tests/distribution/` | Rust 模拟 DN7 ID、登录、权限、发布、限流、签名、重启、HTTP 与 HTTPS 传输和 Action 测试 |
| `tests/*.rs`、`.github/workflows/` | Rust 启动、数据库迁移、前端逻辑、故障记录、部署工具和容器验收及 CI |

运行数据由 `server.data_dir` 指定。`distribution.sqlite3` 保存索引和身份信息，`uploads/`、`staging/`、`releases/` 分别保存临时上传、待提交文件和发布文件。`signing.key` 保存站点签名私钥，`session.key` 保存统一登录会话密钥。公开路径通过内存快照解析。请勿手工改动内部文件或把数据目录设为静态网站根目录。
