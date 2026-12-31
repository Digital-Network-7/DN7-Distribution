# DN7 Distribution

独立的单机软件分发站。一个可执行文件包含公开下载目录、管理后台、发布 API 和 SQLite 支持。管理员按项目签发 Key，构建程序整批发布，访客匿名下载。站点数据和制品都存放在本机。

[English](README.md) · [发布 API](API.md) · [Codex 接入指南](docs/DN7-Distribution-Integration.md) · [部署与运维](deploy/README.md) · [系统架构](ARCHITECTURE.md)

从下载站顶部的「API 文档」打开 `/docs`，可查阅版本查询、下载验签、GitHub Actions 接入和项目发布接口。在线查询仅访问当前站点的公开版本，无需输入 Key。

## 首次启动

从 [Releases](https://github.com/Digital-Network-7/DN7-Distribution/releases) 下载与 `uname -m` 对应的 Linux 单文件程序。放到独立的可写目录，无需安装依赖或解压。文件签名需要 v0.1.5 或更新版本，数据库跟随程序版本。ARM64 将文件名中的 `x86_64` 换为 `aarch64`。

```sh
chmod +x ./dn7-distribution-v0.1.12-linux-x86_64
./dn7-distribution-v0.1.12-linux-x86_64
```

首次运行在程序旁创建 `config.toml` 和 `data/`，启动公开下载站。再次运行沿用原有目录。默认仅监听 `127.0.0.1:8080`，可在配置中修改 `server.listen`。使用后台前需配置 HTTPS 和 DN7 ID。

**升级已有站点前**，请先停服并[备份整个数据目录](deploy/README.md#磁盘快照和在线清理)。v0.1.1 或更早版本需先处理[项目字段变更](deploy/README.md#项目字段变更)。旧 v1 至 v4 数据库及较早版本的站点须先[恢复并验证备份](deploy/README.md#平台元数据升级)，用新程序对停服副本执行 `migrate --config <配置文件路径>`，验证文件和签名后再切换到与软件版本一致的数据目录。

遇到问题请填写[错误反馈表单](https://github.com/Digital-Network-7/DN7-Distribution/issues/new?template=bug_report.yml)。若发生 Rust panic，可附上标准错误或容器日志中的一行 `dn7-panic`。提交前请移除敏感信息。详见[错误反馈说明](deploy/README.md#错误反馈)。

### 后台登录方式

管理后台只支持 DN7 ID。v0.1.11 迁移会删除旧本地账号和登录会话，保留项目、文件、版本、Key、统计和操作记录。未配置身份服务时，后台页面返回 503。公开下载、版本查询、健康检查和项目 Key 发布独立运行。

正式站按 [DN7 ID 示例](deploy/dn7-id.toml)和[部署说明](deploy/README.md#dn7-id-管理后台)配置。Dist 使用 DN7 ID v0.1.9 接口，每次管理请求都实时核验。默认仅系统管理员（`is_system_admin=true`）可进入，支持多位系统管理员。只有他们可以在「设置 → 站点设置 → 后台访问权限」查看和修改授权名单。

正式站 `dist.dn7.cn` 先静默确认 DN7 ID 登录状态，需要交互时在弹窗中显示 DN7 ID 托管的登录表单。SDK 或弹窗加载失败时跳转至 DN7 ID。已取消或无权限时停止自动重试。本地调试保留顶层跳转和回调确认，下载页不加载身份 SDK。

点击「全域退出」后，DN7 ID 在后台底部显示确认框。取消会保留当前页面和会话，确认成功后返回下载站。内嵌确认无法加载时，可手动选择前往 DN7 ID 确认。

正式站可按名称搜索并勾选身份组。用户属于任一已选组即可管理分发站，清空选择后仅系统管理员可进入。「DN7-ID 管理员」组默认没有分发站权限。账号资料与安全设置前往 DN7 ID，退出只结束本设备的全域会话。

[本地调试](deploy/dn7-id-debug.toml)使用独立的调试凭据和数据目录，登记 `https://localhost:8443/admin/oidc/callback`。仅系统管理员可登录，身份组配置入口关闭，退出调试保留正式登录。

程序内置 webpki-roots 根证书数据，用于验证 DN7 ID 服务端证书。详见[数据许可](docs/webpki-roots-LICENSE.md)。

### 从源码构建或指定配置

源码构建需要 Rust 1.96 或更高版本、C/C++ 工具链和 CMake。使用以下命令以指定配置启动下载站。

```sh
cargo build --release --locked
export BIN="$PWD/target/release/dn7-distribution"
cp -n config.example.toml config.toml
"$BIN" check --config config.toml
"$BIN" serve --config config.toml
```

- `check` 离线检查 TOML、TLS 材料和已配置的凭据文件。`serve` 在空目录创建站点。
- 配置 DN7 ID 后，从登记的 HTTPS 源打开 `/admin/`，登录和二次验证均由 DN7 ID 处理。
- [下载站](http://127.0.0.1:8080/) 目录和顶部导航支持 21 种语言和地区版本，API 文档正文支持中英文。两页都自动跟随浏览器语言，无匹配或禁用脚本时显示英文，不提供手动切换，也不改变 URL。[健康检查](http://127.0.0.1:8080/healthz) 成功返回 `ok`。
- 数据目录默认为配置文件旁的 `data/`。首次初始化会创建与程序版本一致的数据库（当前为 `v0.1.12`）并生成站点签名私钥。只允许一个进程持有站点锁。Ctrl+C 或 SIGTERM 停机。公网使用 HTTPS 或可信代理，详见[部署说明](deploy/README.md)。

全站和项目统计共用同一个起始时间。独立 IP 数单独累计，摘要在最后一次完整下载满 90 天后过期，再次下载会重新计数。

## 从项目到下载

1. 在后台进入「项目 → 新建项目」，填写目录路径（例如 `xxx`）和描述。目录路径创建后固定。停用会隐藏目录和直链，保留文件，暂停 API 访问。
2. 在项目页选「手动发布」，填写 `v1.0.0`，选择多个文件或目录，在「系统与架构」下核对每个文件的平台。浏览器通过 Web Crypto 逐个校验，单文件最多 512 MiB，需 HTTPS 或本机回环地址。更大的文件使用 Action 或 API。
3. 全部文件验证完成后，访问 `/xxx/v1.0.0/`。支持目录搜索和排序、查看 SHA-256、HEAD 和单段 Range。发布失败时使用原版本、原身份、相同文件与平台设置重试。下架需确认，已下架版本号永久保留。
4. 「设置」可改站点名称、HTTPS 图标、页脚及并发和带宽上限。全站下载并发默认为 0（不限），单 IP 默认最多 12 个并发下载。带宽默认上限为全站 100 Mbps、单 IP 30 Mbps、单连接 24 Mbps，带宽填 0 表示不限速。新配置用于后续请求。

在「项目 → 编辑项目」中选择「删除项目」，输入目录路径并再次确认后，项目、API Key、版本、文件和项目统计将被永久删除。原链接立即失效，文件由后台回收。目录路径可重新使用。全站累计统计和操作记录保留。

## GitHub 自动发布

在项目页进入「管理 Key → 新建 Key」，或在「API Key」页按描述、目录路径搜索并选择项目。电脑端项目列表在左侧，手机端在顶部。核对签发窗口中的所属项目后再生成 Key。默认勾选上传和发布，按需设置到期时间。明文仅显示一次。在**构建项目的仓库**中创建 Actions Secret `DN7_DISTRIBUTION_KEY`。轮换时先创建新 Key，替换 Secret 并确认发布成功，再撤销旧 Key。

构建任务将多平台文件汇总到 `dist/`，在标签工作流最后加一次发布步骤。以下示例将 `dist/linux/app` 作为 Linux ARM64 正式版发布，请按实际制品修改分类、路径和平台。示例已固定 v0.1.5 使用的文件签名 Action，请替换站点域名。更新 Action 前先审查对应提交。

```yaml
- uses: Digital-Network-7/DN7-Distribution@bfe0cff2205ee964d888e15324782721c76796b4 # v0.1.5 file signatures
  id: release
  with:
    server: https://downloads.example.org
    api-key: ${{ secrets.DN7_DISTRIBUTION_KEY }}
    version: ${{ github.ref_name }}
    files: dist/**
    channel: stable
    platforms: '{"linux/app":{"os":"linux","arch":"aarch64"}}'
```

`dist/linux/app` 发布为 `/xxx/<版本>/linux/app`。`files` 支持逐行填写相对于工作区的 glob，去掉共同的固定目录前缀。使用专门的制品目录，排除隐藏文件和符号链接。若无匹配则失败。成功后通过 `steps.release.outputs.url` 获取链接。完整样例见[标签构建工作流](deploy/example-workflow.yml)。

建议显式填写 `channel`（`stable`、`preview` 或 `none`）及每个文件的[系统与架构](API.md#文件平台)。`platforms` 是以发布相对路径为键的 JSON 对象。省略 `channel` 时按版本号判断，省略 `os` 或 `arch` 时只按文件名推断，传 `null` 可清空对应字段。发布后可在「项目 → 版本记录」中编辑文件平台。

清单变化时，默认返回冲突。在 `with` 下添加 `replace-pending: true` 可丢弃同一 Key 的冲突待发布批次，重建一次。请串行运行同版本任务。若已换 Key，由管理员在「项目 → 版本记录 → 丢弃批次」释放未发布版本号。

请将整个数据目录（含 `signing.key`）放在同一块磁盘上，升级前先做磁盘快照。快照包含私钥，须按私钥标准加密保管并限制访问。`cleanup` 支持在线执行。详见[运维说明](deploy/README.md#磁盘快照和在线清理)。

### 版本通道与签名

测试通过后可直接将预览版转为正式版。为该项目单独签发有「修改版本分类」权限的 Key，调用 [版本分类接口](API.md#修改已发布版本的分类) 并指定 `stable`，无需重新上传或发布。此权限默认不勾选。

项目页可以管理版本分类、锁定 `latest` 和 `preview`、保留版本、预览存储清理。Action 发布后读取一次公开的 `manifest.json`，核对每个文件的 URL、大小、摘要和平台并逐个验签。用 `public-key` 固定独立可信的 Ed25519 公钥（64 个小写十六进制字符）。不指定时信任发布 API 返回的公钥。

站点升级后，将 Action 固定到支持文件签名的已审查提交。旧版 Action 仍依赖分离签名。若新版 Action 在旧站上验签失败，版本可能已经发布，迁移后请用原文件重跑该任务。

## 按平台获取更新

通过 HTTPS 请求 `GET /xxx/latest.json?os=linux&arch=aarch64`，无需项目 Key。三个入口均返回 `version` 和 `files`。每个文件含站点根相对地址 `url`、`bytes`、`sha256` 和 Base64 编码的 `signature`。只返回未指定的平台字段。两项都省略时列出选中版本的全部文件。用可信站点的源地址解析下载路径。

- 带平台参数的 `latest.json` 按 SemVer 选择支持该平台的最高正式版。`/xxx/preview.json?os=linux` 还会考虑预览版，匹配任意架构的 Linux 文件。手动锁定时只检查实际生效的指针目标。
- `/xxx/v1.0.0/manifest.json?arch=aarch64` 只取 `v1.0.0` 的 ARM64 文件，允许 `channel=none`。无匹配返回 404。

`installed_sha256` 可传入本地安装包原件的 SHA-256（64 个小写十六进制字符）。仅当筛选结果恰好一个文件且摘要一致时，返回 204 空正文。多文件或摘要不同则返回 200。客户端仍需比较版本号，确认是否升级。

通过可信渠道取得完整[公钥集](deploy/README.md#签名和镜像校验)，保存为 `keys.json`。按[平台镜像目录说明](API.md#校验平台更新)保存一次查询返回的 200 JSON 和其中列出的全部文件，再执行对应命令。

```sh
dn7-distribution verify --public-key keys.json mirror xxx latest --platform linux aarch64
dn7-distribution verify --public-key keys.json mirror xxx preview --platform linux -
dn7-distribution verify --public-key keys.json mirror xxx v1.0.0 --platform - aarch64
```

命令行和镜像文件名用 `-` 表示省略的一项。每份 Ed25519 签名仅覆盖对应文件 SHA-256 摘要的 32 个原始字节。版本、平台、下载地址和更新选择依赖 HTTPS。单个文件验签通过无法证明它是最新版本，也无法单独防止回滚。命令行已移除 `--min-sequence`。

## 验收

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo build --release --locked
```

测试用 Rust 编写，使用临时站点和本机模拟的 DN7 ID。请准备 Node 24 执行前端逻辑和已有 Action、OpenSSL 生成临时 TLS 证书、Python 3 执行已有部署工具的模拟验收。测试无需真实账号和正式凭据。详见 [CI](.github/workflows/ci.yml)。

具备 Docker 的环境另行运行容器验收。

```sh
cargo test --locked --test container -- --ignored
```
