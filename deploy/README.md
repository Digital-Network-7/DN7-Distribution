# 单机部署与运维

先准备全新目录。配置文件、证书和站点数据由运维保管。示例使用 `downloads.example.org`，按实际域名、端口、证书位置调整。配置中的相对路径以 TOML 文件所在目录为基准。不要让 Web 服务器直接提供数据目录。

## 选择监听方式

- 本机公开下载站使用 [config.example.toml](../config.example.toml)。未配置 DN7 ID 时后台页面返回 503。管理端本地联调使用[独立的调试配置](dn7-id-debug.toml)。
- 独立 HTTPS 使用 [https.toml](https.toml)。提供 PEM 完整证书链与对应私钥，服务用户需能读取。证书更新后重启服务。
- 同机 nginx 使用 [proxy.toml](proxy.toml) 与 [nginx.conf](nginx.conf)。代理负责外部 HTTPS，内部使用私有 HTTP。`server.trusted_proxy` 指定可向管理后台和发布 API 转发明文 HTTP 的代理地址。公开目录、文件和健康检查不按代理名单限制来源。
- `public_origin` 表示用户实际访问的 HTTPS 源，包含非默认端口，无路径和末尾斜杠。反代模式必须填写。浏览器后台提交时校验 Origin。证书配置和代理模式互斥。

## DN7 ID 管理后台

后台统一接入 DN7 ID。程序已移除本地登录、管理员初始化和改密功能，配置不接受旧 `[auth]` 段。`dist.dn7.cn` 必须配置正式身份服务。使用[正式配置示例](dn7-id.toml)，保留实际的监听地址、数据目录和代理地址。在 DN7 ID 只登记一个内部应用，登录只申请 `openid`。

使用 DN7 ID v0.1.9 的内部应用接口。DN7 ID 核验应用、账号和会话，Dist 管理后台准入。**默认允许所有系统管理员（`is_system_admin=true`）进入，可同时有多人。** 仅系统管理员能查看和修改准入名单。内置的「DN7-ID 管理员」组默认无权进入，需按业务需要单独授权。无需在 DN7 ID 重复配置准入组。

正式站登录页通过 DN7 ID SDK 先静默检查，必要时打开同页 iframe。反向代理要保留服务端按页面生成的 CSP、Origin 和 Cookie。仅访客登录页允许加载 ID 脚本及静默请求。依次验证 `/admin/oidc/browser/start`、静默登录或弹窗以及 `/admin/oidc/browser/complete`。本地调试和未使用 `dn7.cn` 域名的站点保留顶层登录。

正式后台的脚本和网络请求限同源，退出确认仅嵌入 `https://id.dn7.cn/embed/logout`。保留 `POST /admin/api/logout?mode=embed` 的查询参数和 `POST /admin/oidc/logout/complete` 的请求体。取消退出应保留当前页面，确认后应返回下载站，其他设备仍可访问。保留已登记的整页退出回调和后端通知地址。

若之前已在 Dist 选过旧「管理员」组，请在启用前复核名单。DN7 ID 升级时可能将该组保留为普通业务组并沿用原 UUID，已有的显式授权仍有效。Dist 不会把它自动替换为新的内置组。

| DN7 ID 登记项 | 正式值 |
| --- | --- |
| 签发方 | `https://id.dn7.cn` |
| 首页 | `https://dist.dn7.cn/admin/` |
| 登录回调 | `https://dist.dn7.cn/admin/oidc/callback` |
| 退出回调 | `https://dist.dn7.cn/admin/oidc/logout/callback` |
| 后端退出通知 | `https://dist.dn7.cn/admin/oidc/backchannel` |
| 事件通知 | `https://dist.dn7.cn/admin/oidc/events` |

1. 将应用 ID、应用密钥和事件通知签名密钥分别放在服务用户独占的文件中，每个文件一行原值，权限 `0400` 或 `0600`。容器以只读方式挂载到 `/run/secrets/`，确保实际服务 UID 可读。使用通知密钥原始字符串，不做 Base64 解码。密钥不进入配置正文、镜像、前端或工作流。轮换后重启服务加载新值。
2. 确保服务能由 HTTPS 访问签发方。反向代理应保留 Host、Origin、Cookie、回调参数、通知请求头和正文，不缓存管理响应。访问日志及错误报告需屏蔽查询串、Cookie、Authorization、表单和请求正文。变更通知使用最长 25 秒的长轮询，代理读超时需留余量。
3. 用服务用户执行 `check --config /etc/dn7/site.toml`，离线检查配置、TLS 材料和凭据文件。旧站按[升级步骤](#数据库升级)操作，新站执行 `serve --config /etc/dn7/site.toml`。首次成功加载身份配置会绑定环境，首次成功登录后绑定签发方和应用标识摘要。凭据与数据目录不一致时后台停止认证。公开下载、健康检查和项目 Key 继续独立运行。
4. 系统管理员登录后，展开「设置 → 站点设置 → 后台访问权限」。服务端用正式凭据调用 `GET /api/v1/app/groups`。列表先显示系统管理员、DN7-ID 管理员，再显示自定义组。按名称搜索并勾选，用户属于任一已选组即可管理分发站。清空后仅系统管理员可进入。点击「刷新身份组」可获取新组并保留未保存的勾选。系统按 UUID 授权，重命名不影响授权，删除后同名重建需重新选择。
5. 验收时检查匿名管理页返回 200 且不含管理数据。已有 DN7 ID 会话时应静默登录，需要交互时显示登录弹窗。确认 SDK 加载失败可跳转到独立登录页，每位系统管理员均可进入，未授权用户收到 403。取消系统管理员资格后，若仍有已授权组，用户应能管理项目且无法修改准入名单。最后一项有效授权移除或到期后，下次管理请求返回 403。撤销会话后管理 API 返回 401。测试账号中心和全域退出，核对其他设备未受影响。确认原有项目、版本、历史记录和项目 Key 保留，GitHub Actions 继续使用原项目 Key。

登录期限由 DN7 ID 控制。通行密钥登录或勾选「记住我」时最长 30 天，连续 7 天无操作失效。密码登录且未勾选时最长 12 小时，连续 30 分钟无操作失效。均以先到的期限为准。后台轮询不延长空闲期。

应用在数据目录生成独立 `session.key`，用于加密服务器端登录材料。请连同 `signing.key` 和 SQLite 一起备份。缺少会话密钥且仍有会话或临时登录数据时，后台停止认证。恢复后须核验配置和密钥，不要使用丢失的密钥重新生成的替代品。隔离验证副本禁止连接正式签发方，避免使用生产刷新令牌或消费生产事件。

签名事件落库后即可确认接收，另有后台任务处理通知、失败重试和补拉。收到 `account.removed` 后删除资料及会话，保留历史审计的操作人。存在可识别的历史记录时，当前回报 `failed` 并记录待复核提示。无关联数据回报 `no_data`，完整删除且无留存时回报 `deleted`。

按事件 ID 与 DN7 ID 的注销处理记录核对。以下查询只读，`done` 为空表示回执仍待发送或重试，有值表示已回报 `failed`，仍需人工确认。请以 DN7 ID 的最终处理记录为准。

```sql
SELECT id, received, done, attempts FROM dn7_inbox
WHERE kind = 'account.removed' AND result = 'failed'
ORDER BY received DESC;
```

### 本地调试

在同一内部应用的「本地调试」页登记 `https://localhost:8443/admin/oidc/callback`，只使用独立的调试 Client ID 和 Secret。按[调试示例](dn7-id-debug.toml)准备独立目录、凭据文件和浏览器信任的本机 HTTPS 证书。示例仅监听 `127.0.0.1:8443`，浏览器访问 `https://localhost:8443/admin/`。证书需覆盖 `localhost`。不要将调试配置挂载到正式数据目录。

调试环境不配置 `event_secret_file`。使用真实 DN7 ID 登录，仅系统管理员可访问，不提供身份组目录、选组、账号中心跳转、事件通知或统一退出。退出调试只撤销调试令牌并清除本站会话。调试凭据过期后在 DN7 ID 续期。

### 容器网络

身份服务需要 DNS 和到 `id.dn7.cn:443` 的 HTTPS 出站连接。只有内部网络的容器可在保留原 Caddy 网络和可信代理地址的同时，增加该应用独用的出站网络。无需发布新的宿主机端口。用不含用户会话的登录请求核对正式凭据、签发方和回调。隔离恢复副本保持断网，不向正式身份服务发请求。

## 数据库升级

从正式版 v0.1.11 升级到 v0.1.12 不改表结构，仍需先停服、备份并验证恢复。用 v0.1.12 Release 程序对隔离恢复副本执行 `migrate --config /etc/dn7/site.toml`，核对 `SELECT version FROM distribution_version WHERE id=1` 返回 `v0.1.12`，检查数据与签名后再切换。直接启动旧库会被拒绝。已有 DN7 ID 用户、会话、业务数据和授权组保留。旧站点设置中的 GitHub 地址会被忽略，下一次保存站点设置时移除。

### v0.1.11 数据库升级

数据库与程序共用完整版本标签，包括预览后缀。v0.1.10 使用的 v4 也须迁移。先按[平台元数据升级](#平台元数据升级)备份并验证恢复，再在停服副本上用目标程序执行 `migrate --config /etc/dn7/site.toml`。迁移事务删除旧 `admin`、`sessions` 表和本地密码登录数据，创建身份、会话、通知和授权组表。项目、文件、签名、指针、Key 和操作历史保留。v4 升级不重签制品。环境绑定发生在配置身份服务并启动时。

用 `SELECT version FROM distribution_version WHERE id=1` 检查版本等于目标程序的完整标签。旧的 `PRAGMA user_version` 置为 0，避免旧程序认领新版数据库。先后升级预览版和正式版时，每次只对上一个版本的副本执行迁移，重复执行同一目标不会重做变更。降级必须使用对应旧版的备份，不能直接改写版本号。暂停生产写入，验收完成后再恢复发布。若必须回退到无统一认证的旧版，先在反向代理封闭所有后台入口，禁止对外提供本地密码登录。

## 客户端 IP 识别

展开「设置 → 站点设置 → 可信代理」即可查看这次管理请求的客户端 IP、直连 IP 和识别结果。保存后自动重新检测，也可点击「重新检测」。只有登录后的管理员能查看当前请求的结果，两个地址相同也可能是代理传入了相同的值。

选择请求头，每行填写一个由自己控制的代理 IP 或 CIDR 网络地址。保存后立即对新请求生效，无需修改访问地址、重启或二次确认。此处的代理名单只用于识别客户端 IP，不授予后台或发布 API 的访问权限，也不改变 TLS 与 Origin 校验。

- 单层 nginx 可使用 `proxy_set_header X-Real-IP $remote_addr;`。单地址请求头（包括 `CF-Connecting-IP` 及自定义头）必须由受信任的代理覆盖。
- 使用 `X-Forwarded-For` 时，入口代理须正确记录来源，后续代理逐跳追加。服务从直连端开始向左跳过可信代理，在首个不受信任的地址处停止。
- 未启用、直连来源不在名单内或请求头缺失、无效时，使用直连 IP。这可能使多个访客共享独立 IP 计数、单 IP 带宽、并发和公开 API 请求限额。
- 首次保存前，沿用 TOML 的 `trusted_proxy` 和 `X-Real-IP`。未配置时默认关闭。后台保存的规则写入数据目录的 `trusted-proxy.json`。磁盘快照包含该文件，迁移主机时请重新核对代理地址。

## 服务器版本来源

服务器安装、升级和回退只使用本项目 [GitHub Releases](https://github.com/Digital-Network-7/DN7-Distribution/releases) 已发布的 Linux 可执行文件。按指定标签和服务器的 `uname -m` 选择 `x86_64` 或 `aarch64`，用发布说明中的 SHA-256 校验下载文件。附件缺失或摘要不符时停止部署。

容器部署时将校验通过的原文件复制进镜像，切换前确认镜像内程序的 SHA-256 与发布说明一致。记录版本标签、架构和摘要。分支构建和临时 CI 产物仅用于测试。

## 错误反馈

从 v0.1.9 起，Rust 发生 panic 时向标准错误写一行 `dn7-panic`。容器部署可用 `docker logs dn7-dist 2>&1 | grep '^dn7-panic '` 查找记录。下面是一条格式示例。

```text
dn7-panic version=0.1.9 os=linux arch=x86_64 at=download.rs:458:17
```

`at` 给出源码文件名、行号和列号。维护者可在相同版本的源码中查找该位置。若运行时未提供位置，会记录 `unknown:0:0`。这条记录不含 panic 消息、完整路径或调用地址。程序被强制终止时可能没有记录。发布流程不再生成或归档独立调试符号，无法仅凭该记录还原完整调用栈。

遇到问题请填写[错误反馈表单](https://github.com/Digital-Network-7/DN7-Distribution/issues/new?template=bug_report.yml)，附上复现步骤、预期和实际结果。有 `dn7-panic` 时可粘贴这一行。请先移除敏感信息，切勿公开密码、API Key、Cookie、私钥或完整配置。

## v0.1.10 下载限制与回退

从 v0.1.9 升级继续使用数据库 v4。升级前按下述流程完成冷备和恢复验证。全站下载并发默认值从 128 改为 0（不限），全站带宽默认仍为 100 Mbps，单 IP 并发默认仍为 12。升级保留已保存的上限。要取消原有上限，在「设置 → 下载限制」把全站并发改为 0 并保存。

回退到 v0.1.9 或更早版本前，若已保存全站并发 0，先在新版后台改为正数（例如 128）并保存。旧版会将已保存的 0 视为没有可用下载名额。

## 同步到下载站

本仓库完成 Linux Release 发布后会调用[同步流程](../.github/workflows/sync-release.yml)。手动发布的 Release 也会触发同步。流程从 GitHub Release 下载 `x86_64` 和 `aarch64` 两个原件，校验大小和 SHA-256 后一起上传到 [dn7-distribution](https://dist.dn7.cn/dn7-distribution/)，再用固定公钥逐个验证文件签名，并核对文件信息。同步不触发服务器部署或清理。

在仓库的 Actions secrets 中配置 `DN7_DISTRIBUTION_KEY`，仅授予该项目上传和发布权限。站点轮换签名密钥时需核对并更新流程中的 `DN7_PUBLIC_KEY`。单个版本重试可在 Actions 的「Sync GitHub Releases to dist.dn7.cn」选择「Run workflow」，填入已发布标签。向 main 推送[补传清单](../.github/distribution-backfill.txt)的变更时，会按文件顺序同步列出的版本。

首次切换文件签名协议时，GitHub Release 可能已成功发布，站点仍在运行旧版本。此时新版 Action 会拒绝旧清单并提示升级。先核对正式 Release 并完成站点迁移，再用原标签重跑同步。使用相同的项目 Key 和原件时，可复用已发布批次。无需重建 Release 或下架原版本。

## 部署验收与旧版本清理

每次升级 `dist.dn7.cn` 前仍需备份并在隔离目录验证恢复。**验收通过后自动清理旧版本、本次升级备份及其专用解密密钥，无需再次确认。** 仅发布 GitHub Release 或同步下载站不触发清理。

1. **验收。** 确认 `dn7-dist` 健康且无异常重启，运行中的程序版本和 SHA-256 与目标 Release 一致。核对配置、数据挂载和签名公钥。通过公网 HTTPS 检查 `/healthz` 和 `/` 返回 200，健康检查正文应为 `ok`。匿名访问 `/admin/` 须返回不缓存的 200 登录页。`/admin/oidc/login` 须以不缓存的 303 指向 DN7 ID 一次性授权地址。禁止跟随或记录该地址。确认下载站已同步目标 Release。任一检查失败，停止清理，保留备份、解密密钥和回退所需文件及镜像。
2. **清理。** 以当前容器实际使用的镜像 ID 为准，保留该镜像、正式版原件和校验记录。逐项删除本服务未被任何容器引用的旧镜像、旧程序及对应构建目录，清除部署产生的临时下载和测试文件。删除前复核容器和镜像 ID，若已发生切换则停止。跳过仍被引用或归属不明的资源并报告。
3. **复核。** 确认只剩当前正式版本，且清理前后容器 ID、启动时间和重启次数均未改变。再次检查公网访问，记录保留版本、清理结果和未清理项。清理失败时保持新版本运行。
4. **清除临时备份。** 每次部署的最后一步运行 [finish_upgrade.py](finish_upgrade.py)。脚本获得部署锁，重新核验运行实例、挂载、正式版摘要、公网访问、公钥和同步文件。通过后只删除指定归档、校验文件和备份内的配置副本，确认目录已删除再删除配对的解密密钥，最后复查服务。若有多个重试批次，对本次升级登记的每个备份 ID 依次执行。失败时停止并报告剩余项，不扩大删除范围。

在生产机上以 root 执行以下命令。脚本可通过 SSH 标准输入传入。先释放上一阶段的部署锁。标签和 x86_64 摘要取自 GitHub Release，公钥使用同步工作流固定的值，备份 ID 为本次冷备时记录的 `pre-vX.Y.Z-YYYYMMDDTHHMMSSZ` 目录名。

```sh
python3 -B deploy/finish_upgrade.py "$TAG" "$RELEASE_SHA256" "$DN7_PUBLIC_KEY" --backup-id "$BACKUP_ID"
```

单独验收时把 `--backup-id "$BACKUP_ID"` 换成 `--check-only`。脚本只处理 `rollback/<备份 ID>/` 下的 `data.tar.gpg`、对应的 `.sha256`、`compose.yaml`、`conf/site.toml`，以及 `~/.config/dn7-dist-backups/<备份 ID>.key`。目录包含其他内容时停止。清理期间不得重启服务、执行全局 Docker 清理、强制删除镜像或调用站点的 `cleanup` 命令。保留在线数据、数据卷、配置及站点签名私钥，不操作 Caddy 或其他服务的资源。

清理后无法从本次备份恢复升级前的数据。若需回退程序，先确认数据兼容，再按[服务器版本来源](#服务器版本来源)从 GitHub Releases 重新下载并校验目标版本。

## v0.1.7 升级与静态资源缓存

从 v0.1.6 升级时沿用数据库 v4，无需迁移。按上述流程验证备份恢复、切换正式版和清理。两个 Linux 程序使用完整链接时优化和单代码生成单元，在计算发布摘要之前移除符号。

站点为 CSS、JavaScript 和 SVG 内嵌原文和 gzip 副本。反向代理应保留请求查询参数、Accept-Encoding 和响应中的 Vary。只有带正确内容哈希的资源可以长期缓存。避免对版本 JSON、管理数据、指针跳转和下载文件套用静态资源缓存规则。

## 公开 API 限流与回退

仅从 v0.1.5 升级到 v0.1.6 时，数据库仍为 v4，无需执行 `migrate`。升级到 v0.1.11 应按上文迁移。升级前按[磁盘快照要求](#磁盘快照和在线清理)备份。旧站沿用原设置，缺少的[公开 API 限流字段](../API.md#公开-api-限流)自动使用默认值。反向代理部署时，在「站点设置 → 可信代理」确认识别出的客户端地址，避免所有用户共用代理的限额。

新版保存下载站、下载限制或公开 API 限流时，会把新增字段写入 `site.settings`。v0.1.5 会拒绝这些字段。需要回退时，先停止服务并备份当前数据，在隔离副本中恢复兼容的旧设置，再用原版本验证启动、下载和签名。单独恢复旧设置可以保留升级后发布的文件和统计，直接恢复整盘快照会同时回退这些数据。

## 平台元数据升级

旧版 v1 至 v4 数据库均需用目标程序显式执行 `migrate`，升级至软件版本号。旧数据库不会在服务启动时自动升级。v0.1.1 及更早的站点须先处理[项目字段变更](#项目字段变更)。升级前安排停服窗口，从 v1 至 v3 迁移时会读取每个已发布文件。

1. 核对当前和目标 GitHub Release。暂停发布、停止服务并确保没有其他写入。按[磁盘快照和在线清理](#磁盘快照和在线清理)备份整个数据目录、配置和签名密钥。快照包含私钥，须加密并限制访问。加密冷备的解密密钥与归档分开保存。
2. 将备份恢复到隔离目录，核对文件摘要、SQLite 完整性、外键和密钥权限。为副本准备独立配置并确认 `data_dir` 指向恢复目录。容器内 `/data` 也必须挂载副本。不要对运行中的站点执行迁移。
3. 以服务用户在隔离环境执行下方命令。示例配置路径仅供隔离容器使用。在宿主机运行时，改用指向副本的配置文件路径。
4. 迁移后检查 `SELECT version FROM distribution_version` 与目标版本一致、`PRAGMA integrity_check` 返回 `ok`、`PRAGMA foreign_key_check` 为空。隔离启动副本，核验公钥、历史文件内容及签名、发布时间、人工指定的平台、指针目标和锁定状态。用三个 JSON 入口检查平台选择及已安装摘要匹配时的 204 响应，确认可下载并验证原文件。
5. 停止隔离实例，再将新服务切换到已验证的副本。保留停服时的原数据和原镜像直到验收完成。失败时保留现场，使用旧程序和配套的升级前数据恢复。切勿让旧程序打开已升级的数据库或覆盖切换后的新写入。

```sh
dn7-distribution migrate --config /etc/dn7/site.toml
```

从 v1 至 v3 迁移时会核对旧清单签名、文件索引和磁盘文件，使用原密钥为已发布文件逐个补签。校验失败会回滚事务。修复数据或重新恢复备份后再重试。v1 按文件名推断平台，v2、v3 保留既有字段，包括手动指定或清空的值。待发布批次在正式发布时签名，原版本号和发布时间保持不变。

**仅从旧 v1 至 v3 迁移时需要同步更新客户端与发布工作流。** 旧客户端依赖的分离签名与指针序号已移除。请按[接入指南](../docs/DN7-Distribution-Integration.md)改为从 HTTPS 查询结果中逐文件验签。将 GitHub Action 固定到支持新协议的已审查提交，站点升级成功后再恢复发布。若自动同步已经对旧站执行，按[同步到下载站](#同步到下载站)重跑。

## 项目字段变更

v0.1.2 新站直接使用精简后的 v1 表结构。旧站的 `projects.name` 在界面中显示为「描述」，原可选列 `projects.description` 已移除。服务拒绝直接打开含旧列的数据库，不会自动修改数据。

从 v0.1.1 或更早版本升级，先停服并备份整个数据目录，确认可以恢复。在副本中验证后，才对停服的原库执行同样的操作。仅当 `PRAGMA table_info(projects)` 确认存在旧列，且旧列内容已获准删除时执行下列 SQL。使用支持 `DROP COLUMN` 的 SQLite。

```sql
PRAGMA foreign_keys = ON;
BEGIN IMMEDIATE;
ALTER TABLE projects DROP COLUMN description;
COMMIT;
PRAGMA integrity_check;
PRAGMA foreign_key_check;
```

完整性检查应返回 `ok`，外键检查应返回空集。核对项目路径、描述和其他数据后再启动新版本。回退到旧程序需要匹配的旧表结构，切勿将旧快照直接覆盖到已有新写入的站点上。

## Linux 服务

准备无登录权限的 `dn7` 用户和组。将二进制安装为 `/usr/local/bin/dn7-distribution`，将选定的配置放入 `/etc/dn7/site.toml`。限制私钥和数据目录的读写权限。以 root 完成以下首次安装步骤。需管理后台时，请同时配置 DN7 ID。

```sh
install -d -m 0700 -o dn7 -g dn7 /var/lib/dn7-distribution
sudo -u dn7 /usr/local/bin/dn7-distribution check --config /etc/dn7/site.toml
install -m 0644 deploy/dn7-distribution.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now dn7-distribution
```

访问 HTTPS 的 `/healthz` 和 `/admin/`。nginx 模式先执行 `nginx -t` 验证配置。上游读超时需覆盖最大批次的落盘与重新校验时间。

## 本地容器测试

在仓库根目录构建测试镜像。容器进程使用 UID/GID 10001，命名卷挂载到 `/data`。默认配置仅用于公开目录冒烟测试。运行后访问 `http://127.0.0.1:8080/healthz`，按 Ctrl+C 停止。

```sh
docker build -t dn7-distribution:local .
docker volume create dn7-data
docker run --rm -p 127.0.0.1:8080:8080 -v dn7-data:/data dn7-distribution:local
```

若要测试独立 HTTPS，可在宿主机准备 `/etc/dn7/site.toml`、证书和私钥，将 `data_dir` 设为 `"/data"`，监听 `0.0.0.0:8443`。确保容器用户能读取挂载的配置和证书。后台联调只使用独立调试凭据，配置的文件路径应对应容器内只读挂载位置。

```sh
docker run -d --name dn7-distribution --restart unless-stopped \
  -p 127.0.0.1:8443:8443 -v dn7-data:/data -v /etc/dn7:/etc/dn7:ro dn7-distribution:local
```

## 磁盘快照和在线清理

首次初始化时，服务在空数据目录中创建带软件版本标签的数据库和签名私钥。

将整个 `server.data_dir` 放在同一块磁盘、同一个快照范围内，包括 `distribution.sqlite3` 及其 WAL、`signing.key`、配置 DN7 ID 后生成的 `session.key`、`uploads/`、`staging/` 和 `releases/`。用磁盘快照备份整套数据，**每次升级前先打快照**。不要单独复制运行中的 SQLite 主文件。

**快照含有签名私钥，启用 DN7 ID 后还包含会话密钥和加密令牌。** 按私钥标准加密保管、限制读取权限，禁止放入公开目录或交给 CI。回滚磁盘会同时回退项目、凭据和指针记录，重新开放前核对密钥状态、指针目标和锁定版本。

以服务用户执行在线清理。

```sh
dn7-distribution cleanup --config /etc/dn7/site.toml
```

- `cleanup` 永久清除已下架版本文件，保留版本占用记录。回收七天未更新的待发布批次及已丢弃批次的残留文件。在线仅清除超过七天的上传临时文件，停服后可清除所有遗留临时文件。执行前打磁盘快照并确认删除范围。
- 后台文件占用按已校验文件求和，未计数据库及传输中的临时文件。下载流量在服务逐块交给 HTTP 响应时累计，包括 Range，不含 HEAD 和协议开销。它不代表客户端实际落盘量。约每 10 秒、读取概览或正常退出时写入 SQLite，异常退出可能损失最后一段统计。

- 下载次数按服务端交完文件响应体计。HEAD 和未传完的请求不计次数。分段下载按同一 IP 与文件合并，覆盖整个文件计一次，空闲 30 分钟或重启后丢弃未合完的记录。最多跟踪 4096 组，每组 128 段。共享 IP 或并行重复下载可能影响计数。
- 概览累计统计完整下载过文件的独立 IP。趋势图按北京时间分日，每天单独去重，可选 7、14、30 天。统计表仅保留带站点随机盐的 IP 摘要，不保存明文 IP。从最后一次完整下载起保留摘要 90 天。服务启动、统计落库和每小时清除过期摘要。累计独立 IP 计数单独保存，不因清理减少，过期后再次下载会重新计数。

- 按项目和北京时间分日汇总下载次数、流量。概览可按近 7、14、30 天的下载次数或流量查看前五名。同值按目录路径升序排列，零值不参与对应排名。下载占比以同期已归属项目的全部下载次数为分母。
- 项目列表展示累计下载次数。更新时间取项目编辑、版本发布和下架中最近的一次。

## 签名和镜像校验

数据目录的 `signing.key` 是站点唯一的 Ed25519 在线私钥，Unix 权限为 `0600`。严禁把私钥放入 CI 或镜像。通过可信渠道向下载方分发 `/.well-known/dn7-distribution.json` 的完整内容。

- 镜像校验命令的 `--public-key` 接收公钥集文件路径，例如 `/trusted/site.json`。文件格式为 `{"format":1,"keys":[...]}`。当前使用一把站点公钥。
- GitHub Action 的 `public-key` 输入使用可信公钥集中的 `keys[0].public_key`，值为 64 个小写十六进制字符。省略时使用发布 API 返回的公钥。

从可信 HTTPS 站点获取一个 200 JSON 响应，在镜像中保存该 JSON 和它列出的全部匹配文件。若返回 204，省略 `installed_sha256` 即可获取正文。按[镜像目录说明](../API.md#校验平台更新)选择对应的命令。

```sh
dn7-distribution verify --public-key /trusted/site.json /mirror xxx latest
dn7-distribution verify --public-key /trusted/site.json /mirror xxx preview --platform linux -
dn7-distribution verify --public-key /trusted/site.json /mirror xxx v1.0.0
```

校验器核对实际文件长度、SHA-256，并使用可信公钥验证 JSON 中的 Base64 签名。签名仅覆盖对应 SHA-256 的 32 个原始字节。版本与文件的对应关系、平台筛选和指针选择由 HTTPS 保障传输。文件验签无法单独证明版本是最新的，客户端应另行比较版本。镜像无需另存分离签名或第二份清单，CLI 已移除 `--min-sequence`。
