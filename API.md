# 发布 API v1

站点的 `GET /docs` 提供中英文接口文档，包括列表、请求示例、GitHub Actions 接入和匿名版本查询工具。页面不要求登录，查询仅向当前站点发送公开的 GET 请求。目录名为 `docs` 的项目仍使用 `/docs/`。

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

## 管理后台认证

管理员会话只用于 `/admin`，项目 Key 只用于 `/api/v1/` 的自动化操作。管理接口继续要求 `X-DN7-Admin: 1`，浏览器携带的 Origin 必须与配置匹配。后台和发布 API 即使共用发布处理器，也不会互相接受凭据。管理员手动发布仍须在请求体指定项目。

管理后台统一使用 DN7 ID。旧本地登录、改密、修改账号接口已移除。未配置身份服务时，管理页面返回 503。生产和调试环境均使用服务端会话与仅限本站的安全 Cookie。

| 请求 | 行为 |
| --- | --- |
| `GET /admin`、`GET /admin/` | 有会话时实时核验后返回后台。正式站无会话时仅返回 200 登录页。调试环境及不适用 SDK 的域名以 303 跳转登录 |
| `GET /admin/oidc/login` | 显式重新发起授权码登录，使用 PKCE S256，只申请 `openid` |
| `GET /admin/oidc/callback` | 验证签发方、浏览器绑定和一次性 state，服务端换码验签，成功后 303 返回 `/admin/` |
| `GET /admin/api/me` | 返回 `mode`（`dn7_id`）、`debug`、`is_system_admin`（布尔值）、`id`、`username`、`nickname`、`picture`。数字 ID 为十进制字符串，头像可为空。通过身份组授权的用户可收到 200 和 `is_system_admin=false` |
| `POST /admin/api/logout` | 提交 `{}`。正式后台优先加 `?mode=embed`，适用站点返回 `action=logout`、`origin`、`request` 和 `frame`。不支持内嵌或未指定模式时返回整页确认的 `url`。调试环境只撤销调试令牌并返回 `{"url":"/"}` |

以下接口仅在正式环境提供，调试环境访问返回 404。

| 请求 | 行为 |
| --- | --- |
| `POST /admin/oidc/browser/start` | 仅限已登记的同源正式站访客。提交 `{"action":"login","screen_hint":"login","silent":true,"dn7_watch":false}`。响应仅有 `action`、`origin`、`request`、`frame`，有效期 5 分钟 |
| `POST /admin/oidc/browser/complete` | 提交 `{"request":"…","receipt":"…"}`。回执由 DN7 ID 签发，有效期 60 秒。完成换码、验签和实时鉴权后设置本站会话 Cookie，返回 204 |
| `GET /admin/api/settings/access` | 仅系统管理员。读取 DN7 ID 身份组目录和已授权组，返回 `{"items":[{"id":"<UUID>","name":"发布组"}],"groups":["<UUID>"]}` |
| `PUT /admin/api/settings/access` | 仅系统管理员。提交 `{"groups":["<UUID>"]}` 覆盖名单，返回保存的 `groups`。重复、失效或未知组返回 422。`{"groups":[]}` 恢复仅系统管理员访问 |
| `POST /admin/api/account-link` | 提交 `{"section":"profile"}` 或 `{"section":"security"}`，顶层打开响应中的 `url`。返回后台后校验 state 并重新读取资料 |
| `GET /admin/api/changes` | 等待账号、设备或授权名单的变动，最长 25 秒。收到 `{"changed":true}` 后重新查询 `/me` |
| `GET /admin/oidc/logout/callback` | 校验独立退出 state，结束对应设备的会话并 303 返回公开首页 |
| `POST /admin/oidc/logout/complete` | 同源提交 `{"request":"…","receipt":"…"}` 和发起退出的本站 Cookie。按一次性票据核验 `action=logout` 与 `ended=true`，清理对应设备会话，返回 204 |
| `POST /admin/oidc/backchannel` | 接收表单 `logout_token`，验证 RS256 和退出声明，按 jti 去重，处理成功或重复均返回 200 |
| `POST /admin/oidc/events` | 接收 DN7 ID 原始 JSON，校验通知时间和 HMAC，按事件 ID 持久去重，成功返回 204 |

协议回调和通知仅按各自协议验证。登录、账号中心和退出地址不接受任意返回 URL。登录、退出、账号中心的临时状态分别有效 10 分钟、5 分钟、30 分钟。通知签名校验输入为 `X-DN7-Time` 的十进制秒字符串、英文句点和未经改写的正文。允许 300 秒时差。签名头 `X-DN7-Signature` 使用 HMAC-SHA256 十六进制。

管理请求只在真实操作时携带 `X-DN7-Activity: 1`，后台轮询、焦点恢复和自动重试均省略。服务端逐次调用 `POST /oauth/introspect`，核对令牌、签发方、客户端、用户、会话、有效期及应用准入。未登录或失效返回 401，失去权限返回 403，无法核验返回 503。管理 API 不发起自动跳转。操作记录的 `actor` 使用 `dn7_id:<数字ID>`，历史本地管理员和项目 Key 的记录保持原值。

两个 `browser` 入口接收 `application/json`，要求精确匹配的 Origin 和本站访客 Cookie。匿名管理入口仅在 `dn7.cn` 及合规子域启用 SDK。`start` 由服务端调用 `/api/v1/app/browser`，浏览器向 ID 静默查询，需要交互时沿用同一请求打开登录弹窗。`complete` 由服务端调用 `/api/v1/app/browser/result`，复核用途、签发方和 state。参数无效返回 400，过期或已使用返回 401，无权限返回 403，本站会话已变化返回 409，身份服务不可用返回 503。取消、拒绝或提交回执后失败时不会自动重新发起授权。公开页面不请求身份服务。

Dist 使用 DN7 ID v0.1.9 内部应用接口。`active=false` 时停止使用该令牌，若没有并发续期取得的新令牌则结束本站会话并返回 401。`active=true` 时必须取得布尔值 `is_system_admin` 和 `groups` 数组。缺少任一字段或无法解析时返回 503。只使用本次内省结果授权，不从用户资料、ID 令牌或先前会话推断权限。

| 实时身份 | 正式后台 | 查看和修改准入名单 | 调试后台 |
| --- | --- | --- | --- |
| `is_system_admin=true` | 允许 | 允许 | 允许 |
| `is_system_admin=false` 且任一 `groups[].id` 命中已选 UUID | 允许 | 403 | 403 |
| 其余有效用户 | 403 | 403 | 403 |

多位系统管理员可以同时管理准入。「DN7-ID 管理员」组与自定义组遵循相同的授权规则。正式站通过服务端调用 `GET /api/v1/app/groups`。选择框保留返回顺序，先列两个内置组，再列自定义组。组名和位置仅用于展示，删除后同名重建的组需要重新勾选。

系统管理员资格或有效身份组变化会触发 `groups.changed`。收到通知后重新查询 `/admin/api/me`。若读写准入名单时返回 403，后台重新核验当前身份，保留仍有效的业务权限，不自动重试写入。

内嵌退出由管理员会话发起，经过实时鉴权。浏览器只在 DN7 ID 退出框中确认，取消时保留当前会话。后端将票据和发起设备绑定 5 分钟。退出回执有效 60 秒，独立于登录票据和整页退出回调。后端退出通知可先于回执到达，此时仍可核销原设备的退出回执。成功后浏览器返回公开首页。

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

上例的内容为三个字节 `abc`，末尾无换行。版本号长度 1–128，限英文字母、数字和 `._+-`，首字符不能为点。每批 1–4096 个文件，单个最多 64 GiB，JSON 请求体上限 2 MiB。摘要使用 64 位小写十六进制。路径使用 UTF-8，以 `/` 分隔，整条不超过 1024 字节，每段最多 255 字节。拒绝空段、`.`、`..`、反斜杠、控制字符、重复路径和文件与目录重名。发行包根目录的 `manifest.json`、`manifest.sig` 和 `manifest.json.sig` 为保留名称，上传时避开这些名称。

响应包含 `id`、`project`、`version`、`channel`、`status`、`created`、`updated`、`signing_key` 和 `files`。时间为 Unix 秒。每个文件返回实际的 `os`、`arch`、文件 `id` 和 `ready`。`ready` 为 0 表示待传，1 表示已校验。ID 视作不透明字符串。批次经历 `pending`、`published`、`removed` 三种状态。公开目录仅展示启用项目中已提交的版本。

### 文件平台

自动发布建议显式填写版本的 `channel` 和每个文件的 `os`、`arch`。两个平台字段独立处理。省略时按文件名推断，传 `null` 清空，传规范名称覆盖。显式输入和查询都使用下表中的小写名称。

| 字段 | 规范名称 |
| --- | --- |
| `os` | `windows`、`linux`、`macos`、`android`、`ios`、`freebsd`、`openbsd`、`netbsd`、`dragonfly`、`solaris`、`illumos`、`aix`、`haiku` |
| `arch` | `x86_64`、`aarch64`、`x86`、`arm`、`riscv64`、`riscv32`、`loongarch64`、`powerpc`、`powerpc64`、`s390x`、`mips`、`mips64`、`wasm32`、`wasm64`、`sparc64` |

推断只看最后一段文件名，按完整标记匹配，忽略大小写。文件名可用别名，例如 `app-Win-x64.zip` 识别为 `windows` 和 `x86_64`，`app-darwin-arm64` 识别为 `macos` 和 `aarch64`。未识别或有冲突的字段留空。上例 `linux/app` 的目录名不参与推断。GitHub Action 的 `platforms` 接收以发布相对路径为键的 JSON 对象，例如 `{"linux/app":{"os":"linux","arch":"aarch64"}}`。

后台项目详情页通过 `GET /admin/api/releases?project=xxx` 只查询当前项目，返回字段和未筛选时相同，省略 `project` 可列出全部项目。发布 API 的 `GET /api/v1/releases` 仍受 Key 的项目和 `read` 权限约束。传入其他项目返回 403，不会显示其他 Key 的待发布批次。

管理员可对已发布文件调用 `PUT /admin/api/releases/{id}/files/{file}/platform`。两个路径参数分别为批次 ID 和文件 ID。请求体只接受 `os`、`arch`，规则同创建清单。例如 `{"os":"linux","arch":null}` 指定系统并清空架构，`{}` 重新推断两项。修改后刷新平台查询，保留文件内容、签名和原发布时间，返回完整批次。

## 发布和重试

1. 保留清单和发起 Key，创建批次。相同项目、版本、发起者与清单返回原记录，文件顺序可变。重试时保持平台字段原样，省略、`null` 和显式值会生成不同的清单摘要。版本号已被其他内容或身份占用时返回 409。
2. 遍历未就绪文件。对每个文件发送一次 PUT，正文为文件本身，建议使用 `application/octet-stream`。服务先校验身份和权限，再分配上传名额。全站最多同时上传 16 个文件，每把项目 Key 最多 4 个。名额已满返回 429，分块间隔超过 60 秒会超时。每个文件接收与校验限时 5 分钟加每 512 KiB 1 秒（向上取整），最多 6 小时，超时返回 408。传输中断后查询进度，再重传未完成的整份文件。已完成文件不会被覆盖。
3. 向发布接口发送 `{}`。服务校验并持久化文件后，为每个文件签名。签名和发布状态在同一事务中保存，签名失败不发布。首次响应丢失时可重试创建、查询或提交，读取已发布结果的 `url`。下载文件响应含 `ETag`、`X-Checksum-SHA256` 和 `Accept-Ranges: bytes`。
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

版本号按原文匹配，`v1.2.0` 和 `1.2.0` 是两个版本。请求体只接受 `channel`，可填 `stable`、`preview` 或 `none`。无需项目名、批次 ID 或文件。操作保留版本号、制品及发布时间，更改分类时自动重新计算指针和平台查询结果，文件签名保持不变。

如果没有更高版本或手动锁定，成功响应示例如下。

```json
{"ok":true,"version":"v1.2.0","channel":"stable","changed":true,"latest":"v1.2.0","preview":"v1.2.0"}
```

`latest` 与 `preview` 返回按现有规则计算的目标，无目标时为 `null`。重复设置相同分类返回 `changed: false`，不会写入操作记录。Key 无效返回 401，未授权返回 403，项目内无此版本返回 404，待发布或已下架返回 409，非法分类返回 422。

## 固定地址

`/<项目>/latest/` 与 `/<项目>/preview/` 及其下的文件、目录和清单路径都返回不缓存的 302。跳转只替换版本段，保留路径编码、末尾斜杠和查询参数。latest 选最高正式版，preview 选最高正式版或预览版。去掉可选前缀 v 按 SemVer 排序，构建元数据不影响优先级。未分类和无法解析的版本不参与。无目标返回 404。版本号不能为 `latest`、`preview`，也不能以 `latest.` 或 `preview.` 开头。以上判断忽略大小写。

后台可手动锁定。preview 锁低于 latest 时临时使用 latest，锁本身保留。锁定目标下架或分类变得不适用后恢复自动选择。下架后重新计算目标。下架、调整分类和锁定指针均无需签名。

## 按平台解析版本

在站点根路径通过 HTTPS 发送 GET 或 HEAD，无需项目 Key。三个入口均按相同规则返回 `version` 和 `files`。静态镜像及客户端需切换到[文件签名协议](#签名元数据)。[接入指南](docs/DN7-Distribution-Integration.md)提供检查更新、下载与验签示例。

| GET 路径 | 选择范围 |
| --- | --- |
| `/xxx/latest.json?os=linux&arch=aarch64` | 支持 Linux ARM64 的最高正式版 |
| `/xxx/preview.json?os=linux` | 支持 Linux 的最高正式版或预览版 |
| `/xxx/v1.0.0/manifest.json?arch=aarch64` | 只查 `v1.0.0` 的 ARM64 文件，也可查询 `none` 版本 |

可选参数按下列规则组合，每项最多一次。

| 参数 | 说明 |
| --- | --- |
| `os`、`arch` | 使用[规范名称](#文件平台)。同一文件须满足所有指定条件。未指定的维度不限，包括值为 `null` 的文件。不传平台条件则返回选中版本的全部文件 |
| `installed_sha256` | 已安装制品的 SHA-256，64 个小写十六进制字符。以原始下载文件计算，安装器或压缩包应在安装成功后记录原件摘要。首次获取或需要完整响应时省略 |

自动指针按[固定地址](#固定地址)的 SemVer 规则选择包含匹配文件的最高版本。例如最新正式版仅有 Windows 文件，Linux 查询可以返回较早的正式版。手动锁定时只检查实际生效的目标。固定版本始终只查该版本。`installed_sha256` 仅在选版和平台筛选完成后用于判断是否需要返回正文。

| HTTP 状态 | 说明 |
| --- | --- |
| `200` | 返回匹配的文件列表。省略摘要、唯一文件摘要不同或匹配多个文件时均返回 `200`。客户端仍需比较版本 |
| `204` | 恰好匹配一个文件且其摘要等于 `installed_sha256`。无响应正文，表示文件字节一致，版本号可能不同 |
| `404` | 项目不存在或停用、版本不存在、无有效目标或无匹配文件 |
| `410` | 指定的固定版本已下架 |
| `422` | 参数重复、未知、为空、平台名不规范或摘要格式不合法 |
| `429` | 达到[公开 API 限额](#公开-api-限流)。响应带 `Retry-After: 1`，至少等待指定秒数再重试，连续受限时延长间隔并限制重试次数 |

上文的 `abc` 示例经 `GET /xxx/latest.json?os=linux&arch=aarch64` 选中时返回以下结构。为便于阅读，示例以占位符代替实际签名。

```json
{
  "version": "v1.0.0",
  "files": [
    {
      "url": "/xxx/v1.0.0/linux/app",
      "bytes": 3,
      "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
      "signature": "<Base64>"
    }
  ]
}
```

- `url` 为站点根相对路径，指向选中的固定版本。版本和各路径段按 UTF-8 分别转义，`+` 编码为 `%2B`。使用预设的 HTTPS 站点根地址解析。
- `files` 每项都包含 `url`、`bytes`、`sha256` 和 `signature`。请求已指定的维度省略，未指定的维度保留，值可能为 `null`。只传 `os` 时返回 `arch`，只传 `arch` 时返回 `os`，未指定平台时两者都返回。
- 已知唯一目标内容为 `abc` 时，在示例查询后追加 `&installed_sha256=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad` 会得到 `204`。检查状态后再解析 JSON。下载文件的 `ETag` 仍可用于断点续传。

### 公开 API 限流

所有项目的 `latest.json`、`preview.json`、固定版本的 `manifest.json` 和公钥集 `/.well-known/dn7-distribution.json` 共用限额。GET 和 HEAD 各计一次，返回 `204` 或查询出错也计入。目录、302 跳转、文件下载、管理和发布接口沿用各自规则。

默认每个来源每秒补充 20 次请求额度，最多积攒 50 次。额度用完后，每 50 毫秒恢复一次。来源按站点可信代理设置识别，IPv4 按单地址、IPv6 按 `/64` 网段计算。全站默认不限速。

管理员在「站点设置 → 公开 API 限流」保存后立即生效。管理请求须携带管理员会话和 `X-DN7-Admin: 1` 请求头。`GET /admin/api/settings` 返回下列字段。向同一路径发送 `PATCH` 可单独保存此卡片，恢复默认值时提交 `{"card":"api_limits","api_rps":0,"api_ip_rps":20,"api_ip_burst":50}`。

| 字段 | 整数范围 | 含义 |
| --- | --- | --- |
| `api_rps` | 0–1000000 | 全站每秒请求数。0 关闭全站限制，启用时最多积攒一秒的额度 |
| `api_ip_rps` | 0–1000000 | 单 IP 每秒请求数。0 关闭单 IP 限制 |
| `api_ip_burst` | 1–1000000 | 单 IP 可积攒的最大请求次数。仅在单 IP 限制启用时生效 |

### 校验平台更新

1. `200` 时核对版本号、目标平台、项目和版本的路径前缀。项目有多种安装包时按自身规则选出唯一目标，避免自动降级。拒绝非本站 URL、重定向和越界路径。
2. 将文件流式下载到临时目录，核对字节数和 SHA-256，用可信公钥验证文件条目中的[签名](#签名元数据)。一次查询加一次文件下载即可。任一步失败均不得安装。
3. 离线校验时下载不带 `installed_sha256` 的一份 JSON 和其中列出的所有文件，以 `mirror` 为根目录存放。按 `url` 的项目、版本和文件相对路径逐段解码保存。

| 正文的本地路径 | `verify` 的版本与平台参数 |
| --- | --- |
| `mirror/xxx/latest.json` | `latest` |
| `mirror/xxx/latest.linux.aarch64.json` | `latest --platform linux aarch64` |
| `mirror/xxx/preview.linux.-.json` | `preview --platform linux -` |
| `mirror/xxx/v1.0.0/manifest.json` | `v1.0.0` |
| `mirror/xxx/manifest@v1.0.0.-.aarch64.json` | `v1.0.0 --platform - aarch64` |

例如将上述查询正文保存为 `mirror/xxx/latest.linux.aarch64.json`，将对应文件保存为 `mirror/xxx/v1.0.0/linux/app`，然后运行以下命令。

```sh
dn7-distribution verify --public-key keys.json mirror xxx latest --platform linux aarch64
```

本地文件名和 `--platform` 参数用 `-` 表示未指定的维度，两项不能同时为 `-`。未筛选时省略 `--platform`。

## 下载与限额

- 单段有效字节范围返回 206。多段范围、未知单位、格式错误以及空文件的 `bytes=0-` 均按完整文件返回 200。有效单段请求的起点达到或超过文件长度时返回 416，响应带 `Content-Range: bytes */<长度>`。
- 发送文件时，若 HTTP 层连续 60 秒未读取下一块数据，服务会断开底层连接并释放下载名额。此规则也适用于直连 HTTPS。服务端的限速等待不计入空闲时间。
- 下载并发和带宽限额按 IPv4 单地址、IPv6 /64 网段计算。独立下载 IP 仍按实际客户端地址统计。
- 分段记录按实际 IP 和文件归组。每个限额来源最多保留 64 组，全站最多 4096 组。达到上限时，优先在超限来源内淘汰最久未使用的记录，否则在全站淘汰。


## 项目存储

已发布文件和待发布批次的声明大小均计入配额。默认无限制，超限策略默认为拒绝。拒绝模式可以将上限调到当前用量以下。后台显示「已超限」，已发布文件仍可下载，超限期间创建新批次和提交未完成批次均返回 413。创建与提交时分别检查，无法腾出空间返回 413。自动回收在提交事务内整版下架，按旧预览版、未分类、正式版排序。三组内均按 `published_order` 从旧到新删除。SemVer 只用于判断预览版是否早于当前 preview 指针。发布时，最近一个已发布版本受保护，即新版本提交前最后一次成功发布的版本。指针生效目标、手动锁定和管理员保留的版本也受保护。已下架版本号不复用，公开地址返回 410。

自动回收模式下，管理后台调低上限时先预览删除清单，再提交确认。清单变动后旧确认失效。文件在公开快照更新后异步回收。

## 签名元数据

发布时站点为每个文件的 SHA-256 摘要签名。文件签名跟随查询结果内嵌在 `files[].signature`。公钥集和公开查询仅接受 GET 和 HEAD，响应头带 `Cache-Control: no-store`，有正文时使用 UTF-8 JSON。

| 内容 | 格式 |
| --- | --- |
| `/.well-known/dn7-distribution.json` | 公钥集 `{"format":1,"keys":[...]}`，当前一个密钥。密钥记录含 `format=1`、`algorithm=Ed25519`、`public_key` 和 `key_id` |
| `public_key`、`key_id` | 公钥原始 32 字节的小写十六进制表示。`key_id` 为这 32 字节的 SHA-256 小写十六进制摘要 |
| `files[].sha256` | 64 个小写十六进制字符 |
| `files[].signature` | 64 字节 Ed25519 签名，按标准 Base64 编码并保留填充，共 88 个字符 |

对下载文件重新计算 SHA-256，将 32 字节原始摘要作为普通 Ed25519 的消息，使用预置可信公钥和 Base64 解码后的签名验证。避免把十六进制摘要文本、原文件或 JSON 当作验签消息。签名只认证文件内容。项目、版本、分类、平台、下载地址和更新时效依靠 HTTPS 站点，文件签名本身无法识别旧版本重放或文件归属错误。修改分类和平台信息无需重签文件。

新协议移除了清单及指针的分离签名、序号和时效检查。站点、客户端、CLI 和 Action 需配套升级。Action 发布后读取固定版本的公开 `manifest.json`，与批次及本地文件逐项核对并验证文件签名。默认从批次的 `signing_key` 获取公钥。建议由独立可信渠道核对后，在 `public-key` 参数中固定公钥。
