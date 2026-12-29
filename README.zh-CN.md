# DN7 Distribution

独立的单机软件分发站。一个可执行文件包含公开下载目录、管理后台、发布 API 和 SQLite 支持。管理员按项目签发 Key，构建程序整批发布，访客匿名下载。站点数据和制品都存放在本机。

[English](README.md) · [发布 API](API.md) · [Codex 接入指南](docs/DN7-Distribution-Integration.md) · [部署与运维](deploy/README.md) · [系统架构](ARCHITECTURE.md)

## 首次启动

从 [Releases](https://github.com/Digital-Network-7/DN7-Distribution/releases) 下载与 `uname -m` 对应的 Linux 单文件程序。放到独立的可写目录，无需安装依赖或解压。文件签名需要 v0.1.5 或更新版本，数据库需升级到 v4。ARM64 将文件名中的 `x86_64` 换为 `aarch64`。

```sh
chmod +x ./dn7-distribution-v0.1.10-linux-x86_64
./dn7-distribution-v0.1.10-linux-x86_64
```

首次运行自动在程序旁创建 `config.toml` 和 `data/`。按提示为 `admin` 设置密码，服务随即启动。再次运行直接使用原有配置和账号。默认仅监听 `127.0.0.1:8080`，端口占用时可修改配置中的 `server.listen`。

**升级已有站点前**，请先停服并[备份整个数据目录](deploy/README.md#磁盘快照和在线清理)。v0.1.1 或更早版本需先处理[项目字段变更](deploy/README.md#项目字段变更)。使用 v1、v2 或 v3 数据库的站点须先[恢复并验证备份](deploy/README.md#平台元数据升级)，用新程序对停服副本执行 `migrate --config <配置文件路径>`，验证文件和签名后再切换到升级后的 v4 数据目录。

遇到问题请填写[错误反馈表单](https://github.com/Digital-Network-7/DN7-Distribution/issues/new?template=bug_report.yml)。若发生 Rust panic，可附上标准错误或容器日志中的一行 `dn7-panic`。提交前请移除敏感信息。详见[错误反馈说明](deploy/README.md#错误反馈)。

### 从源码构建或指定配置

源码构建需要 Rust 1.96 或更高版本、C/C++ 工具链和 CMake。以下是独立的手动初始化方式，已运行过单文件程序的站点无需再执行 `init`。

```sh
cargo build --release --locked
export BIN="$PWD/target/release/dn7-distribution"
cp -n config.example.toml config.toml
"$BIN" check --config config.toml
"$BIN" init --config config.toml
"$BIN" serve --config config.toml
```

- `check` 只检查 TOML 与 TLS 材料。`init` 交互输入两次密码，长度 12–256 字节，无默认密码。自动化可通过标准输入传入一行。每个数据目录只能初始化一次。初始账号为 `admin`，可在初始化命令末尾加 `--username <账号>` 指定。
- [后台](http://127.0.0.1:8080/admin/) 需要同时输入账号与密码。通过「设置 → 账号与密码」或点击顶部账号可修改两者，修改时须验证当前密码。账号区分大小写，长度为 1–64 个字符，不含空白和控制字符。仅改账号时将新密码和确认框留空。会话最长 12 小时，退出使当前会话失效，修改账号或密码使所有会话失效。`serve` 在空目录也能启动，初始化管理员前不能登录。
- [下载站](http://127.0.0.1:8080/) 以浏览器语言显示 21 种语言和地区版本，无匹配或禁用脚本时显示英文。语言不改变 URL。[健康检查](http://127.0.0.1:8080/healthz) 成功返回 `ok`。
- 数据目录默认为配置文件旁的 `data/`。首次初始化会创建 v4 数据库并生成站点签名私钥。只允许一个进程持有站点锁。Ctrl+C 或 SIGTERM 停机。公网使用 HTTPS 或可信代理，详见[部署说明](deploy/README.md)。

全站和项目统计共用同一个起始时间。独立 IP 数单独累计，摘要在最后一次完整下载满 90 天后过期，再次下载会重新计数。

## 从项目到下载

1. 在后台进入「项目 → 新建项目」，填写目录路径（例如 `xxx`）和描述。目录路径创建后固定。停用会隐藏目录和直链，保留文件，暂停 API 访问。
2. 在项目页选「手动发布」，填写 `v1.0.0`，选择多个文件或目录，在「系统与架构」下核对每个文件的平台。浏览器通过 Web Crypto 逐个校验，单文件最多 512 MiB，需 HTTPS 或本机回环地址。更大的文件使用 Action 或 API。
3. 全部文件验证完成后，访问 `/xxx/v1.0.0/`。支持目录搜索和排序、查看 SHA-256、HEAD 和单段 Range。发布失败时使用原版本、原身份、相同文件与平台设置重试。下架需确认，已下架版本号永久保留。
4. 「设置」可改站点名称、HTTPS 图标、页脚、GitHub 链接、管理员密码及并发和带宽上限。全站下载并发默认为 0（不限），单 IP 默认最多 12 个并发下载。带宽默认上限为全站 100 Mbps、单 IP 30 Mbps、单连接 24 Mbps，带宽填 0 表示不限速。新配置用于后续请求。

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
export BIN=target/release/dn7-distribution
python3 -B tests/workflow.py
python3 -B tests/resilience.py
python3 -B tests/versions.py
python3 -B tests/signing.py
python3 -B tests/platforms.py
python3 -B tests/transfer.py
node --test tests/sync-release.cjs
python3 -B tests/action.py
node scripts/test-directory.cjs
sh scripts/test-container.sh
```

测试使用临时站点。Action 测试需要 Node 24 和 OpenSSL，浏览器测试需要可解析的 `playwright-core` 及 `CHROME_BIN` 指向 Chrome，容器测试需要 Docker。具体依赖见 [CI](.github/workflows/ci.yml)。
