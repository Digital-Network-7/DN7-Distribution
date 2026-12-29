# 发布 API v1

调用地址为站点 HTTPS 根地址加 `/api/v1`。下表中的发布请求携带 `Authorization: Bearer <项目 Key>`，JSON 使用 `Content-Type: application/json`。调用方只能指定逻辑文件路径。服务端根据 Key 选择项目，自动化请求省略 `project`。项目停用、Key 过期、禁用或撤销后，后续请求失效。

| 请求 | 权限 | 成功结果 |
| --- | --- | --- |
| `POST /releases` | upload | 新建 201，重复 200，均返回完整批次 |
| `GET /releases/{id}` | 发起者或 read | 查询进度及文件 ID，其他 Key 无法访问待发布批次 |
| `PUT /releases/{id}/files/{file_id}` | 发起者、upload | 原始字节流，长度和 SHA-256 均匹配后返回 `{"ready":true}` |
| `POST /releases/{id}/publish` | 发起者、publish | 提交全部文件，返回完整批次及相对目录 `url` |
| `POST /releases/{id}/discard` | 发起者、upload | 丢弃待发布批次，立即释放版本号。`cleanup_pending` 为真时用 `cleanup` 回收残留文件 |
| `PUT /versions/{version}/channel` | classify | [修改已发布版本的分类](#修改已发布版本的分类)，返回是否变更和两个指针的目标 |
| `GET /releases` | read | 项目内版本数组，含状态、文件数、总字节和时间 |
| `DELETE /releases/{id}` | delete | 仅下架已发布版本，永久保留版本号。待发布返回 409。后台异步回收，残留文件可通过 [cleanup](deploy/README.md) 清理 |

客户端下载更新使用公开的[平台解析接口](#按平台解析版本)，无需项目 Key。文件平台修改使用管理员会话。

## 创建清单

```json
{
  "version": "v1.0.0",
  "channel": "stable",
  "files": [
    {
      "path": "linux/app",
      "os": "linux",
      "arch": "aarch64",
      "bytes": 3,
      "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    }
  ]
}
```

上例的内容为三个字节 `abc`，末尾无换行。版本号长度 1–128，限英文字母、数字和 `._+-`，首字符不能为点。每批 1–4096 个文件，单个最多 64 GiB，JSON 请求体上限 2 MiB。摘要使用 64 位小写十六进制。路径使用 UTF-8，以 `/` 分隔，整条不超过 1024 字节，每段最多 255 字节。拒绝空段、`.`、`..`、反斜杠、控制字符、重复路径和文件与目录重名。

响应包含 `id`、`project`、`version`、`channel`、`status`、`created`、`updated` 和 `files`。时间为 Unix 秒。每个文件返回实际的 `os`、`arch`、文件 `id` 和 `ready`。`ready` 为 0 表示待传，1 表示已校验。ID 视作不透明字符串。批次经历 `pending`、`published`、`removed` 三种状态。公开目录仅展示启用项目中已提交的版本。

### 文件平台

自动发布建议显式填写版本的 `channel` 和每个文件的 `os`、`arch`。两个平台字段独立处理。省略时按文件名推断，传 `null` 清空，传规范名称覆盖。显式输入和查询都使用下表中的小写名称。

| 字段 | 规范名称 |
| --- | --- |
| `os` | `windows`、`linux`、`macos`、`android`、`ios`、`freebsd`、`openbsd`、`netbsd`、`dragonfly`、`solaris`、`illumos`、`aix`、`haiku` |
| `arch` | `x86_64`、`aarch64`、`x86`、`arm`、`riscv64`、`riscv32`、`loongarch64`、`powerpc`、`powerpc64`、`s390x`、`mips`、`mips64`、`wasm32`、`wasm64`、`sparc64` |

推断只看最后一段文件名，按完整标记匹配，忽略大小写。文件名可用别名，例如 `app-Win-x64.zip` 识别为 `windows` 和 `x86_64`，`app-darwin-arm64` 识别为 `macos` 和 `aarch64`。未识别或有冲突的字段留空。上例 `linux/app` 的目录名不参与推断。GitHub Action 的 `platforms` 接收以发布相对路径为键的 JSON 对象，例如 `{"linux/app":{"os":"linux","arch":"aarch64"}}`。

管理员可对已发布文件调用 `PUT /admin/api/releases/{id}/files/{file}/platform`。两个路径参数分别为批次 ID 和文件 ID。请求体只接受 `os`、`arch`，规则同创建清单。例如 `{"os":"linux","arch":null}` 指定系统并清空架构，`{}` 重新推断两项。修改后重签相关元数据，保留制品和原发布时间，返回完整批次。

## 发布和重试

1. 保留清单和发起 Key，创建批次。相同项目、版本、发起者与清单返回原记录，文件顺序可变。重试时保持平台字段原样，省略、`null` 和显式值会生成不同的清单摘要。版本号已被其他内容或身份占用时返回 409。
2. 遍历未就绪文件。对每个文件发送一次 PUT，正文为文件本身，建议使用 `application/octet-stream`。服务先校验身份和权限，再分配上传名额。全站最多同时上传 16 个文件，每把项目 Key 最多 4 个。名额已满返回 429，分块间隔超过 60 秒会超时。每个文件接收与校验限时 5 分钟加每 512 KiB 1 秒（向上取整），最多 6 小时，超时返回 408。传输中断后查询进度，再重传未完成的整份文件。已完成文件不会被覆盖。
3. 向发布接口发送 `{}`。仅在所有文件校验并持久化后提交。首次响应丢失时可重试创建、查询或提交，读取已发布结果的 `url`。下载文件响应含 `ETag`、`X-Checksum-SHA256` 和 `Accept-Ranges: bytes`。
4. 轮换 Key 时先处理未完成的批次。新 Key 无法接管旧批次。管理员可在项目版本记录中丢弃待发布批次。
5. 原 Key 遇到待发布清单变化时，创建请求返回 409 和 `{"error":"pending_manifest_conflict","pending_id":"..."}`。确认旧任务已结束后，可向该 ID 的丢弃接口发送 `{}`，再创建新批次。若已发布或下架，丢弃返回 409。已丢弃的 ID 返回 404。

| HTTP | 处理 |
| --- | --- |
| 400、415、422 | 检查 JSON、输入约束、长度和摘要 |
| 401、403 | 检查身份、密钥状态、项目和权限 |
| 404 | 记录不存在或不属于该项目 |
| 409 | 文件尚未齐全或版本冲突，检查原批次 |
| 413、507 | 缩小清单、文件或释放站点空间 |
| 408、429、5xx | 检查连接、限额和站点状态，针对暂时故障退避重试。Action 对 429 等待 5、10、20 秒，遇到更长的 `Retry-After` 延长至最多 120 秒 |

自定义业务错误返回 `{"error":"..."}`，框架或代理错误可能返回纯文本。客户端应先检查 HTTP 状态，避免记录 Authorization、Key 或任意服务端正文。可参考[原生 Node 客户端](action/publish.cjs)。

## 版本分类

创建批次或使用 Action 时可传 `channel`，取值为 `stable`、`preview` 或 `none`。省略时只看版本号，按 `- . _ +` 拆分。任一片段以 alpha、beta、rc、pre、preview、dev、nightly、canary 或 snapshot 开头（忽略大小写）即为 preview，其余为 stable。管理员可修改已发布版本的分类，重试发布不会覆盖后台修改。

### 修改已发布版本的分类

在「管理 Key」中新建或轮换 Key，勾选「修改版本分类」（`classify`）。可以只授予这一项。它允许调整本项目内任何已发布的版本，包含由管理员或其他 Key 发布的版本。默认的上传和发布权限不包含此能力。

例如，测试通过后将已发布的 `v1.2.0` 从预览版转为正式版。在 CI 中把授权 Key 存入密钥变量 `DN7_CLASSIFY_KEY`，并替换示例域名。

```sh
curl --fail-with-body -X PUT 'https://downloads.example.org/api/v1/versions/v1.2.0/channel' \
  -H "Authorization: Bearer ${DN7_CLASSIFY_KEY}" \
  -H 'Content-Type: application/json' \
  --data '{"channel":"stable"}'
```

版本号按原文匹配，`v1.2.0` 和 `1.2.0` 是两个版本。请求体只接受 `channel`，可填 `stable`、`preview` 或 `none`。无需项目名、批次 ID 或文件。操作保留版本号、制品及发布时间，更改分类时自动重签清单和指针。签名失败会回滚。

如果没有更高版本或手动锁定，成功响应示例如下。

```json
{"ok":true,"version":"v1.2.0","channel":"stable","changed":true,"latest":"v1.2.0","preview":"v1.2.0"}
```

`latest` 与 `preview` 返回按现有规则计算的目标，无目标或下架后等待补签时为 `null`。重复设置相同分类返回 `changed: false`，不会重复签名或写入操作记录。Key 无效返回 401，未授权返回 403，项目内无此版本返回 404，待发布或已下架返回 409，非法分类返回 422。

## 固定地址

`/<项目>/latest/` 与 `/<项目>/preview/` 及其下的文件、目录和清单路径都返回不缓存的 302。跳转只替换版本段，保留路径编码、末尾斜杠和查询参数。latest 选最高正式版，preview 选最高正式版或预览版。去掉可选前缀 v 按 SemVer 排序，构建元数据不影响优先级。未分类和无法解析的版本不参与。无目标返回 404。版本号不能为 `latest`、`preview`，也不能以 `latest.` 或 `preview.` 开头。以上判断忽略大小写。

后台可手动锁定。preview 锁低于 latest 时临时使用 latest，锁本身保留。锁定目标下架或分类变得不适用后恢复自动选择。下架时若签名失败，目标发生变化的指针跳转、记录及签名暂时返回 404。后台续签成功后恢复提供。发布和修改分类仍要求签名成功。

## 按平台解析版本

直接查询下载站根路径下的指针或版本清单，无需项目 Key。分离签名在 `.json` 后加 `.sig`，保留相同的查询参数。旧版独立查询接口已移除。

| 查询正文 | 分离签名 | 选择范围 |
| --- | --- | --- |
| `/xxx/latest.json?os=linux&arch=aarch64` | `/xxx/latest.json.sig?os=linux&arch=aarch64` | 支持 Linux ARM64 的最高正式版 |
| `/xxx/preview.json?os=linux` | `/xxx/preview.json.sig?os=linux` | 支持 Linux 的最高正式版或预览版 |
| `/xxx/v1.0.0/manifest.json?arch=aarch64` | `/xxx/v1.0.0/manifest.json.sig?arch=aarch64` | 仅查 `v1.0.0` 的 ARM64 文件，允许 `channel=none` |

只接受 `os` 和 `arch` 的[规范名称](#文件平台)。省略一项时，该字段不限，包括值为 `null` 的文件。两项都传时，同一文件必须同时满足两项。两项都省略时返回[原始指针或完整清单](#签名元数据)。

自动指针按[固定地址](#固定地址)的 SemVer 规则选择包含匹配文件的最高版本。例如最新正式版仅有 Windows 文件，Linux 查询可以返回较早的正式版。手动锁定时只检查实际生效的目标。固定版本始终只查该版本。

- 参数重复、未知（含 `track`）、值为空或不规范（含 `-`）返回 422。
- 项目不存在或停用、版本不存在、没有匹配文件或平台指针已过期时返回 404。已下架的固定版本返回 410。

| 筛选结果字段 | 含义 |
| --- | --- |
| `type`、`format`、`algorithm`、`key_id` | 平台指针为 `resolution`，固定版本为 `filtered_manifest`。其余三项为 `1`、`Ed25519` 和签名公钥标识 |
| `project`、`version`、`channel` | 项目、选中版本及其实际分类 |
| `os`、`arch` | 查询条件，未指定的字段为 `null` |
| `manifest_url`、`manifest_sha256` | 未筛选的完整清单地址及其原始正文的 SHA-256 |
| `files` | 所有匹配文件，每项含 `path`、`bytes`、`sha256`、实际的 `os` 和 `arch`、下载地址 `url` |
| `name`、`sequence`、`expires` | 仅平台指针含这三项。名称为 `latest` 或 `preview`，序号和到期时间（Unix 秒）沿用对应的项目指针 |
| `published_at` | 仅固定版本筛选结果含此项，与完整清单的发布时间（Unix 秒）一致 |

配置 `server.public_origin` 时，`manifest_url` 和文件 `url` 为 HTTPS 绝对地址，否则为以 `/` 开头的站内路径。

### 校验平台更新

1. 用可信[公钥集](#签名元数据)和分离签名验证筛选正文的原始字节。核对格式、算法、密钥标识、类型、项目、平台及指针名或固定版本号。验证指针时还要确认分类符合指针规则、`expires` 晚于当前可信时间，并拒绝低于同一 `(project, name, os, arch)` 已验证最高序号的结果。
2. 从 `manifest_url` 和该地址加 `.sig` 取得完整清单及分离签名，验证原始正文的 SHA-256 和签名。核对项目、版本、分类及固定版本的发布时间。按相同条件筛选完整清单，核对文件无遗漏或重复，逐项比对路径、平台、下载地址、长度和摘要，再校验下载文件。
3. 全部通过后才更新指针的最高序号。若恰逢签名切换，可重新获取并校验整组元数据。校验失败时停止更新。

离线校验时按下表保存上述三个查询的原始正文，分离签名保存在同名文件后加 `.sig` 的路径。将完整的 `manifest.json`、`manifest.json.sig` 和按相对路径保存的全部匹配文件放入 `mirror/xxx/<选中版本>/`。

| 筛选正文的本地路径 | `verify` 的版本与平台参数 |
| --- | --- |
| `mirror/xxx/latest.linux.aarch64.json` | `latest --platform linux aarch64` |
| `mirror/xxx/preview.linux.-.json` | `preview --platform linux -` |
| `mirror/xxx/manifest@v1.0.0.-.aarch64.json` | `v1.0.0 --platform - aarch64` |

```sh
dn7-distribution verify --public-key keys.json mirror xxx latest --platform linux aarch64
```

本地文件名和 `--platform` 参数用 `-` 表示未指定的维度，两项不能同时为 `-`。再次校验指针时追加 `--min-sequence N`，将 `N` 换成已验证的最高序号。固定版本不传此参数。

## 下载与限额

- 单段有效字节范围返回 206。多段范围、未知单位、格式错误以及空文件的 `bytes=0-` 均按完整文件返回 200。有效单段请求的起点达到或超过文件长度时返回 416，响应带 `Content-Range: bytes */<长度>`。
- 发送文件时，若 HTTP 层连续 60 秒未读取下一块数据，服务会断开底层连接并释放下载名额。此规则也适用于直连 HTTPS。服务端的限速等待不计入空闲时间。
- 登录限速、下载并发和带宽限额按 IPv4 单地址、IPv6 /64 网段计算。登录记录最多保留 4096 个来源。独立下载 IP 仍按实际客户端地址统计。
- 分段记录按实际 IP 和文件归组。每个限额来源最多保留 64 组，全站最多 4096 组。达到上限时，优先在超限来源内淘汰最久未使用的记录，否则在全站淘汰。


## 项目存储

已发布文件和待发布批次的声明大小均计入配额。默认无限制，超限策略默认为拒绝。拒绝模式可以将上限调到当前用量以下。后台显示「已超限」，已发布文件仍可下载，超限期间创建新批次和提交未完成批次均返回 413。创建与提交时分别检查，无法腾出空间返回 413。自动回收在提交事务内整版下架，按旧预览版、未分类、正式版排序。三组内均按 `published_order` 从旧到新删除。SemVer 只用于判断预览版是否早于当前 preview 指针。发布时，最近一个已发布版本受保护，即新版本提交前最后一次成功发布的版本。指针生效目标、手动锁定和管理员保留的版本也受保护。已下架版本号不复用，公开地址返回 410。

自动回收模式下，管理后台调低上限时先预览删除清单，再提交确认。清单变动后旧确认失效。文件在公开快照更新后异步回收。

## 签名元数据

所有地址仅接受 GET 和 HEAD。返回 UTF-8 JSON，响应头带 `Cache-Control: no-store`。

| 地址 | 内容 |
| --- | --- |
| `/.well-known/dn7-distribution.json` | Ed25519 公钥集 `{"format":1,"keys":[...]}`，当前仅一把，按签名的 `key_id` 选择唯一匹配项。`keys[0].public_key` 为 32 字节小写十六进制，`key_id` 为公钥原始字节的 SHA-256 |
| `/<项目>/<版本>/manifest.json` | `type=manifest`，含项目、版本、channel、published_at（Unix 秒）及按路径排序的 files，每项含 path、bytes、sha256、os、arch |
| `/<项目>/latest.json`、`/<项目>/preview.json` | `type=pointer`，含 project、name、version、manifest_sha256、sequence 和 expires（Unix 秒）。无目标时返回 404 |
| 上述清单或指针加 `os` 或 `arch` 查询参数 | [按平台解析版本](#按平台解析版本)，返回 `filtered_manifest` 或 `resolution` |
| 上述清单或指针的路径加 `.sig` | 分离签名，`signature` 为 64 字节小写十六进制。另支持把 `.json` 替换为 `.sig`，保留相同的查询参数 |

公钥、签名和被签名对象都带 `format=1`、`algorithm=Ed25519`、`key_id`。签名覆盖原始 JSON 字节。验证时不得解析再序列化。发行包根目录保留 `manifest.json`、`manifest.json.sig` 和 `manifest.sig`。更改分类或文件平台会重签清单，保留最初发布时间和制品内容。

指针有效期 24 小时，剩余 12 小时以内自动续签。序号按项目和指针独立记录，取上次值加一与当前 Unix 毫秒数中的较大值。时钟落后于已记录序号超过 1 秒时暂停签名并报警，容差内序号仍严格递增。使用可信的本地时间校验有效期，保存已验证的最高序号，拒绝更小的序号。有效期内尚未见过更新序号的客户端仍可能收到旧的有效记录。

Action 发布后核对服务端签名、分类、项目、版本、发布时间、文件平台与本地制品清单。默认从发布 API 响应取得公钥。使用独立可信来源固定 `public-key` 可避免仅依赖该响应建立信任。
