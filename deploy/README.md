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

## 同步到下载站

本仓库完成 Linux Release 发布后会调用[同步流程](../.github/workflows/sync-release.yml)。手动发布的 Release 也会触发同步。流程从 GitHub Release 下载 `x86_64` 和 `aarch64` 两个原件，校验大小和 SHA-256 后一起上传到 [dn7-distribution](https://dist.dn7.cn/dn7-distribution/)，再用固定公钥验证站点签名和清单。同步不触发服务器部署或清理。

在仓库的 Actions secrets 中配置 `DN7_DISTRIBUTION_KEY`，仅授予该项目上传和发布权限。站点轮换签名密钥时需核对并更新流程中的 `DN7_PUBLIC_KEY`。单个版本重试可在 Actions 的「Sync GitHub Releases to dist.dn7.cn」选择「Run workflow」，填入已发布标签。向 main 推送[补传清单](../.github/distribution-backfill.txt)的变更时，会按文件顺序同步列出的版本。

## 部署验收与旧版本清理

每次切换生产版本，**验收通过后自动清理，无需再次确认**。服务器只保留当前运行的正式版本。仅发布 GitHub Release 不触发服务器清理。

1. **验收。** 确认 `dn7-dist` 健康且无异常重启，运行中的程序版本和 SHA-256 与目标 Release 一致。核对配置、数据挂载和签名公钥。通过公网 HTTPS 访问 `/healthz`、`/` 和 `/admin/`，三者都应返回 200，健康检查正文应为 `ok`。任一检查失败，停止清理并保留回退所需文件和镜像。
2. **清理。** 以当前容器实际使用的镜像 ID 为准，保留该镜像、正式版原件和校验记录。逐项删除本服务未被任何容器引用的旧镜像、旧程序及对应构建目录，清除部署产生的临时下载和测试文件。删除前复核容器和镜像 ID，若已发生切换则停止。跳过仍被引用或归属不明的资源并报告。
3. **复核。** 确认只剩当前正式版本，且清理前后容器 ID、启动时间和重启次数均未改变。再次检查公网访问，记录保留版本、清理结果和未清理项。清理失败时保持新版本运行。

清理期间不得重启服务、执行全局 Docker 清理、强制删除镜像或调用站点的 `cleanup` 命令。保留站点数据、数据卷、配置、密钥及备份，不操作 Caddy 或其他服务的资源。

清理后如需回退，按[服务器版本来源](#服务器版本来源)从 GitHub Releases 重新下载并校验目标版本。

## 平台元数据升级

升级到 v0.1.4 时，v1、v2 数据库都需要先备份，再用新版程序执行一次显式迁移。v0.1.1 及更早的站点须先完成下文的[项目字段变更](#项目字段变更)。已是 v3 时再次运行迁移不会重复改写元数据。

1. 按[磁盘快照和在线清理](#磁盘快照和在线清理)备份数据、配置和签名密钥，并核实上一个 Release 版本。停止服务，确保没有写入。使用加密冷备时，对完整目录打包，密钥与归档分开保存。
2. 先在隔离目录恢复一份副本，核对文件摘要、SQLite 完整性和外键。设置副本的 `data_dir`，保留原站点 `public_origin`。用新 Release 以服务用户运行以下命令，验证副本能升级且清单、指针、平台解析和原文件均可读取。容器内配置的 `/data` 必须指向副本。
3. 验证通过后，对停服的原数据目录执行相同命令，再启动新服务。验收前保留原镜像。如果迁移失败，先核对结构版本和原数据再恢复旧服务。迁移已提交时，旧程序只可使用升级前的完整备份，切勿用旧程序直接打开 v3。

```sh
dn7-distribution migrate --config /etc/dn7/site.toml
```

迁移在一个事务内完成。v1 先增加 `files.os`、`files.arch`，按文件名推断平台并重签完整清单。v2 保留已有平台信息（包括手动指定或清空的值）、完整清单及其签名。两者都会为历史版本生成筛选清单和签名，更新平台查询结果并递增指针序号。原文件、发布时间和站点密钥保持不变。

切换前请把使用旧平台查询地址的客户端更新为 `latest.json`、`preview.json` 或指定版本的 `manifest.json`，签名请求使用与正文相同的查询参数。原有发布请求可按原参数重试。手动更改平台后，后台立即刷新签名和查询结果。平台校验命令和文件布局见[按平台解析版本](../API.md#按平台解析版本)。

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

首次初始化时，服务在空数据目录中创建 v3 数据库和签名私钥。

将整个 `server.data_dir` 放在同一块磁盘、同一个快照范围内，包括 `distribution.sqlite3` 及其 WAL、`signing.key`、`uploads/`、`staging/` 和 `releases/`。用磁盘快照备份整套数据，**每次升级前先打快照**。不要单独复制运行中的 SQLite 主文件。

**快照含有签名私钥。** 按私钥标准加密保管、限制读取权限，禁止放入公开目录或交给 CI。回滚磁盘会同时回退项目、凭据和指针记录，重新开放前核对密钥状态、指针目标和序号。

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

数据目录的 `signing.key` 是站点唯一的 Ed25519 在线私钥，Unix 权限为 0600。严禁把私钥放入 CI 或镜像。通过可信渠道向下载方分发 `/.well-known/dn7-distribution.json` 的完整内容。

- 镜像校验命令的 `--public-key` 接收公钥集文件路径，例如 `/trusted/site.json`。文件格式为 `{"format":1,"keys":[...]}`，必须恰有一把公钥匹配签名的 `key_id`。单个公钥对象无法通过校验。
- GitHub Action 的 `public-key` 输入使用可信公钥集中的 `keys[0].public_key`，值为 64 位小写十六进制字符串。

```sh
dn7-distribution verify --public-key /trusted/site.json /mirror xxx latest
dn7-distribution verify --public-key /trusted/site.json /mirror xxx preview --min-sequence 1730000000000
dn7-distribution verify --public-key /trusted/site.json /mirror xxx v1.0.0
```

镜像验证从镜像根目录读取项目下的指针、清单、`.json.sig` 和原始文件。固定版本可直接验证清单。验证指针时，请在命令成功后记录输出的序号，下一次传给 `--min-sequence`（示例数字仅作占位）。镜像客户端需要可信时钟和公钥。

服务器时钟落后于已记录指针序号超过 1 秒时，服务暂停签名并报警。请校准服务器时间，不要手动修改序号。
