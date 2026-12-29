# 单机部署与运维

先准备全新目录。配置文件、证书和站点数据由运维保管。示例使用 `downloads.example.org`，按实际域名、端口、证书位置调整。配置中的相对路径以 TOML 文件所在目录为基准。不要让 Web 服务器直接提供数据目录。

## 选择监听方式

- 本机开发使用 [config.example.toml](../config.example.toml)。普通 HTTP 的管理员和发布接口仅对回环来源开放。
- 独立 HTTPS 使用 [https.toml](https.toml)。提供 PEM 完整证书链与对应私钥，服务用户需能读取。证书更新后重启服务。
- 同机 nginx 使用 [proxy.toml](proxy.toml) 与 [nginx.conf](nginx.conf)。代理负责外部 HTTPS，内部使用私有 HTTP。`server.trusted_proxy` 指定可向管理后台和发布 API 转发明文 HTTP 的代理地址。公开目录、文件和健康检查不按代理名单限制来源。
- `public_origin` 表示用户实际访问的 HTTPS 源，包含非默认端口，无路径和末尾斜杠。反代模式必须填写。浏览器后台提交时校验 Origin。证书配置和代理模式互斥。

## 客户端 IP 识别

展开「设置 → 站点设置 → 可信代理」即可查看这次管理请求的客户端 IP、直连 IP 和识别结果。保存后自动重新检测，也可点击「重新检测」。只有登录后的管理员能查看当前请求的结果，两个地址相同也可能是代理传入了相同的值。

选择请求头，每行填写一个由自己控制的代理 IP 或 CIDR 网络地址。保存后立即对新请求生效，无需修改访问地址、重启或二次确认。此处的代理名单只用于识别客户端 IP，不授予后台或发布 API 的访问权限，也不改变 TLS 与 Origin 校验。

- 单层 nginx 可使用 `proxy_set_header X-Real-IP $remote_addr;`。单地址请求头（包括 `CF-Connecting-IP` 及自定义头）必须由受信任的代理覆盖。
- 使用 `X-Forwarded-For` 时，入口代理须正确记录来源，后续代理逐跳追加。服务从直连端开始向左跳过可信代理，在首个不受信任的地址处停止。
- 未启用、直连来源不在名单内或请求头缺失、无效时，使用直连 IP。这可能使多个访客共享独立 IP 计数、单 IP 带宽、并发和登录频率限制。
- 首次保存前，沿用 TOML 的 `trusted_proxy` 和 `X-Real-IP`。未配置时默认关闭。后台保存的规则写入数据目录的 `trusted-proxy.json`。磁盘快照包含该文件，迁移主机时请重新核对代理地址。

## 服务器版本来源

服务器安装、升级和回退只使用本项目 [GitHub Releases](https://github.com/Digital-Network-7/DN7-Distribution/releases) 已发布的 Linux 可执行文件。按指定标签和服务器的 `uname -m` 选择 `x86_64` 或 `aarch64`，用发布说明中的 SHA-256 校验下载文件。附件缺失或摘要不符时停止部署。

容器部署时将校验通过的原文件复制进镜像，切换前确认镜像内程序的 SHA-256 与发布说明一致。记录版本标签、架构和摘要。分支构建和临时 CI 产物仅用于测试。

## 故障回溯与调试符号

v0.1.8 起，Rust 发生 panic 时自动向标准错误写出一条以 `dn7-panic` 开头的记录。可在 `docker logs dn7-dist` 或进程管理器日志中查找。记录包含程序版本、架构、Build ID、源码文件名与行列号，以及主程序最多 192 个调用地址。日志不会输出 panic 消息、参数或请求内容。请将这类日志仅提供给维护者。

`mode=link` 表示已把返回地址移回调用指令范围并扣除加载偏移，直接用匹配的调试文件查行即可。`truncated=true` 表示还有更深的帧。`mode=runtime` 或缺少 Build ID 时无法自动配对。此功能覆盖 Rust panic，无法捕获进程被强制终止、内存耗尽或所有原生崩溃。编译优化也可能合并调用帧。

### 发布与保管

[Linux 构建流程](../.github/workflows/linux-binaries.yml) 使用优化级别 2、完整 LTO 和单代码生成单元。每个架构从同一次编译中分出调试文件，在精简后核对 Build ID、解析源码行、验证首次启动与重启。普通 `cargo build --release` 仅生成精简程序。

发布流程使用 [age](https://age-encryption.org/) 和 [维护者公钥](symbols.agepub) 加密调试文件及包含提交号、版本、架构、Build ID 和两个文件 SHA-256 的清单。只有两个可直接运行的程序进入 Release 和下载站。不要上传解密私钥或明文调试文件。符号解密密钥与站点的 `signing.key` 独立，不能相互替代。

GitHub Actions 对加密归档设置 90 天保留期，实际期限受仓库配置约束。**每次部署前**从对应 Linux release 运行记录下载两个 `symbols-<版本>-<架构>` 产物，取出其中的 `.debug.zip.age` 文件，使用正式 Release 原件执行以下验证并长期归档。校验失败时保留现有服务。不要把长期符号档案或专用私钥放进生产数据目录、部署备份或临时构建目录。

在维护机安装 Python 3、age 和 GNU binutils，指定已核对的发布标签和提交号。`RELEASE_DIR` 中放入两个正式程序，`SEALED_DIR` 中放入两个加密文件。将 `SYMBOL_STORE` 和 `AGE_IDENTITY` 分别设为长期保存目录和私钥路径。

```sh
set -eu
tag=v0.1.8
revision=$(git rev-parse "$tag^{commit}")
for arch in x86_64 aarch64; do
  name="dn7-distribution-$tag-linux-$arch"
  python3 scripts/symbols.py verify "$RELEASE_DIR/$name" \
    "$SEALED_DIR/$name.debug.zip.age" --commit "$revision" \
    --identity "$AGE_IDENTITY" --store "$SYMBOL_STORE"
done
```

验证时只在私有临时目录解密。归档路径为 `<保存目录>/<版本>/<文件名>.<Build ID>.debug.zip.age`，重复执行不会覆盖不同内容。独立备份私钥并限制为维护者可读。轮换时先更新公钥，并保留旧私钥用于已有档案。若遗失私钥，重新编译相同提交也无法保证得到匹配的调试文件。

### 离线定位

将原始日志中从 `dn7-panic` 起的整行赋给 `PANIC_LINE`。准备匹配的程序原件和加密档案后执行以下命令。工具会拒绝架构、提交、Build ID、文件摘要或地址模式不匹配的输入。

```sh
python3 scripts/symbols.py verify "$BINARY" "$ARCHIVE" \
  --commit "$revision" --identity "$AGE_IDENTITY" --trace "$PANIC_LINE"
```

从 v0.1.7 升级到 v0.1.8 继续使用数据库 v4。按下述步骤完成冷备、恢复验证、切换与清理。

## 同步到下载站

本仓库完成 Linux Release 发布后会调用[同步流程](../.github/workflows/sync-release.yml)。手动发布的 Release 也会触发同步。流程从 GitHub Release 下载 `x86_64` 和 `aarch64` 两个原件，校验大小和 SHA-256 后一起上传到 [dn7-distribution](https://dist.dn7.cn/dn7-distribution/)，再用固定公钥逐个验证文件签名，并核对文件信息。同步不触发服务器部署或清理。

在仓库的 Actions secrets 中配置 `DN7_DISTRIBUTION_KEY`，仅授予该项目上传和发布权限。站点轮换签名密钥时需核对并更新流程中的 `DN7_PUBLIC_KEY`。单个版本重试可在 Actions 的「Sync GitHub Releases to dist.dn7.cn」选择「Run workflow」，填入已发布标签。向 main 推送[补传清单](../.github/distribution-backfill.txt)的变更时，会按文件顺序同步列出的版本。

首次切换文件签名协议时，GitHub Release 可能已成功发布，站点仍在运行旧版本。此时新版 Action 会拒绝旧清单并提示升级。先核对正式 Release 并完成站点迁移，再用原标签重跑同步。使用相同的项目 Key 和原件时，可复用已发布批次。无需重建 Release 或下架原版本。

## 部署验收与旧版本清理

每次升级 `dist.dn7.cn` 前仍需备份并在隔离目录验证恢复。**验收通过后自动清理旧版本、本次升级备份及其专用解密密钥，无需再次确认。** 仅发布 GitHub Release 或同步下载站不触发清理。

1. **验收。** 确认 `dn7-dist` 健康且无异常重启，运行中的程序版本和 SHA-256 与目标 Release 一致。核对配置、数据挂载和签名公钥。通过公网 HTTPS 访问 `/healthz`、`/` 和 `/admin/`，三者都应返回 200，健康检查正文应为 `ok`。确认下载站已同步目标 Release。任一检查失败，停止清理，保留备份、解密密钥和回退所需文件及镜像。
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

从 v0.1.5 升级时，数据库仍为 v4，无需执行 `migrate`。升级前按[磁盘快照要求](#磁盘快照和在线清理)备份。旧站沿用原设置，缺少的[公开 API 限流字段](../API.md#公开-api-限流)自动使用默认值。反向代理部署时，在「站点设置 → 可信代理」确认识别出的客户端地址，避免所有用户共用代理的限额。

新版保存下载站、下载限制或公开 API 限流时，会把新增字段写入 `site.settings`。v0.1.5 会拒绝这些字段。需要回退时，先停止服务并备份当前数据，在隔离副本中恢复兼容的旧设置，再用原版本验证启动、下载和签名。单独恢复旧设置可以保留升级后发布的文件和统计，直接恢复整盘快照会同时回退这些数据。

## 平台元数据升级

数据库 v1、v2、v3 均需用新版程序显式执行 `migrate` 升至 v4。旧数据库不会在服务启动时自动升级。v0.1.1 及更早的站点须先处理[项目字段变更](#项目字段变更)。升级前安排停服窗口，迁移会读取每个已发布文件。

1. 核对当前和目标 GitHub Release。暂停发布、停止服务并确保没有其他写入。按[磁盘快照和在线清理](#磁盘快照和在线清理)备份整个数据目录、配置和签名密钥。快照包含私钥，须加密并限制访问。加密冷备的解密密钥与归档分开保存。
2. 将备份恢复到隔离目录，核对文件摘要、SQLite 完整性、外键和密钥权限。为副本准备独立配置并确认 `data_dir` 指向恢复目录。容器内 `/data` 也必须挂载副本。不要对运行中的站点执行迁移。
3. 以服务用户在隔离环境执行下方命令。示例配置路径仅供隔离容器使用。在宿主机运行时，改用指向副本的配置文件路径。
4. 迁移后检查 `PRAGMA user_version` 为 4、`PRAGMA integrity_check` 返回 `ok`、`PRAGMA foreign_key_check` 为空。隔离启动副本，核验公钥、历史文件内容及签名、发布时间、人工指定的平台、指针目标和锁定状态。用三个 JSON 入口检查平台选择及已安装摘要匹配时的 204 响应，确认可下载并验证原文件。
5. 停止隔离实例，再将新服务切换到已验证的副本。保留停服时的原数据和原镜像直到验收完成。失败时保留现场，使用旧程序和配套的升级前数据恢复。切勿让旧程序打开 v4 数据库或覆盖切换后的新写入。

```sh
dn7-distribution migrate --config /etc/dn7/site.toml
```

迁移核对旧清单签名、文件索引和磁盘文件，使用原密钥为已发布文件逐个补签。校验失败会回滚事务。修复数据或重新恢复备份后再重试。v1 按文件名推断平台，v2、v3 保留既有字段，包括手动指定或清空的值。待发布批次在正式发布时签名，原版本号和发布时间保持不变。

**同步更新客户端与发布工作流。** 旧客户端依赖的分离签名与指针序号已移除。请按[接入指南](../docs/DN7-Distribution-Integration.md)改为从 HTTPS 查询结果中逐文件验签。将 GitHub Action 固定到支持新协议的已审查提交，站点升级成功后再恢复发布。若自动同步已经对旧站执行，按[同步到下载站](#同步到下载站)重跑。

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

准备无登录权限的 `dn7` 用户和组。将二进制安装为 `/usr/local/bin/dn7-distribution`，将选定的配置放入 `/etc/dn7/site.toml`。限制私钥和数据目录的读写权限。以 root 完成以下首次安装步骤。

```sh
install -d -m 0700 -o dn7 -g dn7 /var/lib/dn7-distribution
sudo -u dn7 /usr/local/bin/dn7-distribution check --config /etc/dn7/site.toml
sudo -u dn7 /usr/local/bin/dn7-distribution init --config /etc/dn7/site.toml
install -m 0644 deploy/dn7-distribution.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now dn7-distribution
```

访问 HTTPS 的 `/healthz` 和 `/admin/`。nginx 模式先执行 `nginx -t` 验证配置。上游读超时需覆盖最大批次的落盘与重新校验时间。

## 本地容器测试

在仓库根目录构建测试镜像。容器进程使用 UID/GID 10001，命名卷挂载到 `/data`。默认容器配置用于本机公开目录冒烟测试，桥接网络访问后台和 API 需要配置 TLS 或可信代理。

```sh
docker build -t dn7-distribution:local .
docker volume create dn7-data
docker run --rm -it -v dn7-data:/data dn7-distribution:local init --config /etc/dn7/site.toml
```

例如在宿主机准备 `/etc/dn7/site.toml`、证书和私钥，套用独立 HTTPS 配置，将 `data_dir` 设为 `"/data"`，监听 `0.0.0.0:8443`。确保容器用户能读取挂载的配置和证书。

```sh
docker run -d --name dn7-distribution --restart unless-stopped \
  -p 8443:8443 -v dn7-data:/data -v /etc/dn7:/etc/dn7:ro dn7-distribution:local
```

## 磁盘快照和在线清理

首次初始化时，服务在空数据目录中创建 v4 数据库和签名私钥。

将整个 `server.data_dir` 放在同一块磁盘、同一个快照范围内，包括 `distribution.sqlite3` 及其 WAL、`signing.key`、`uploads/`、`staging/` 和 `releases/`。用磁盘快照备份整套数据，**每次升级前先打快照**。不要单独复制运行中的 SQLite 主文件。

**快照含有签名私钥。** 按私钥标准加密保管、限制读取权限，禁止放入公开目录或交给 CI。回滚磁盘会同时回退项目、凭据和指针记录，重新开放前核对密钥状态、指针目标和锁定版本。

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
