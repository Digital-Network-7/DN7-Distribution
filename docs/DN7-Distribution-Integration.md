# DN7-Distribution 接入指南

面向接入项目的 Codex 和维护者，适用 **发布 API v1 和内嵌文件签名的公开查询协议**。目标站点为 [dist.dn7.cn](https://dist.dn7.cn/)。本文可以单独复制到其他仓库，无需取得分发站源码或服务器权限。

> **给 Codex 的任务**
>
> 在当前仓库接入 DN7-Distribution。先读项目约定、版本来源、现有 Release 工作流、各平台制品清单和更新入口。保留现有构建和安装方式。让 GitHub Release 发布成功后把全部目标文件原样同步一次。客户端按安装包目标平台查询更新，处理 `204` 和 `200`，下载后核对文件长度、SHA-256 和 Ed25519 签名，再交给原有安装流程。按本文的验收清单补测试。完成时列出改动、平台映射、需要维护者配置的项目和实际验证结果。若本次只授权开发，使用临时项目或测试夹具验收，不向正式目录发测试版。

**切换前先确认协议。** 本文描述文件签名方案，旧版 v0.1.4 的元数据签名客户端和 Action 不兼容。先确认目标站点已升级，查询具体版本的 `manifest.json` 应返回带 `signature` 的文件列表。再启用相同协议的客户端、CLI 和固定提交的发布 Action。未升级的站点请沿用[旧版接入指南](https://github.com/Digital-Network-7/DN7-Distribution/blob/v0.1.4/docs/DN7-Distribution-Integration.md)。

| 要完成的工作 | 入口 |
|---|---|
| 给新项目接入自动发布 | [一、配置](#setup) · [二、工作流](#publish) |
| 给客户端加“检查更新” | [三、选平台与查版本](#platform) · [四、下载和验签](#verify) |
| 直接跑通一次公开下载 | [五、可运行示例](#demo) |
| 提交前自测、排查失败 | [六、验收和排错](#tests) |

<a id="setup"></a>

## 一、确定项目与信任配置

先确定下表五项。`my-app` 代表你的项目。`dn7-distribution` 只用于公开查询和下载演示，不要把其他项目的文件发布到这个目录。

| 配置 | 示例 | 从哪里取得 |
|---|---|---|
| 项目目录 `PROJECT` | `my-app` | [管理后台](https://dist.dn7.cn/admin/)新建项目所填的目录路径，不带斜杠。另填项目描述 |
| 版本 | `v1.2.3` | 现有 GitHub Release 的完整标签。客户端另从自身构建信息读取当前版本 |
| 附件映射 | `my-app-v1.2.3-linux-aarch64` → `linux` / `aarch64` | 检查真实附件名、目标平台、文件类型与构建矩阵，按需修改第二节 |
| 发布密钥 | `DN7_DISTRIBUTION_KEY` | 只给该项目签发 `upload` 和 `publish` 权限。在 GitHub 仓库的 [Settings → Secrets and variables → Actions → Repository secrets](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets) 保存。值只交给发布步骤 |
| 验签公钥 | 下方的 `public_key` | 发布 Action 和客户端共同固定。它是公开信息，可以随客户端分发 |

**发布密钥只用于 CI。** 客户端读取公开接口、清单和文件都不带 Key。不要把项目 Key 写进代码、安装包、日志或对话。客户端和 CI 都不需要站点私钥。

以下为编写时核对的 `dist.dn7.cn` 公钥集，可保存为 `keys.json`，供离线验签使用。通过已信任的项目配置或站点维护者核对后固定。轮换时通过可信渠道更新，不能在验证失败后自动信任下载站新返回的密钥。[公开公钥集](https://dist.dn7.cn/.well-known/dn7-distribution.json)供对照。

```json
{
  "format": 1,
  "keys": [{
    "format": 1,
    "algorithm": "Ed25519",
    "key_id": "937bf989e98165da4a18f0a0ac35276053cfe4c8030ab7574e15c9ca2b7d9440",
    "public_key": "0cb1d2202aefcf160317b9270706db522a0d50eff73bd68adfc89c3a0690f412"
  }]
}
```

<a id="publish"></a>

## 二、GitHub Actions 自动发布

**每个版本只提交一个完整批次。** 让各平台完成构建、测试并上传 GitHub Release，最后由一个任务下载指定附件原件、校验、一次发布。不要让每个矩阵任务分别发布同一个版本号。这里的同步只更新下载目录，不部署服务器，也不替用户安装更新。

### 2.1 选择触发方式

- **仓库已有自动发布工作流**。保存下面的文件，并按 2.3 在原工作流中增加下游任务。用仓库 `GITHUB_TOKEN` 创建 Release 通常不会触发另一个 `release: published` 工作流，不能只依赖事件监听。[GitHub 触发规则](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow)
- **维护者手动发布 Release**。先将全部附件传到草稿，发布后由 `release: published` 自动同步。这个事件也覆盖预发布版。[GitHub 发布事件](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#release)
- **补传已发布版本**。在 Actions → Sync release to DN7 → Run workflow 填入真实标签。保留原标签和附件。若仓库使用会触发发布事件的其他令牌，在事件监听和显式调用中只保留一条自动触发路径。

### 2.2 新建 `.github/workflows/dn7-distribution.yml`

模板使用 GitHub 托管的 Ubuntu、Python 3 和 GitHub CLI。发布步骤已固定 [v0.1.5](https://github.com/Digital-Network-7/DN7-Distribution/releases/tag/v0.1.5) 使用的文件签名 Action。更新时先审查对应提交，继续使用完整的 40 位提交 SHA。接入时替换 `PROJECT`、文件名公式和目标列表。只发布 Linux 的项目删掉两个 Windows 条目。附件名无需改成示例格式，但要匹配实际 GitHub Release。不同版本支持的平台不同时，按该版本的发布计划列出预期附件，避免把意外缺包当作成功。

模板将 GitHub 预发布版映射为 `preview`，其余映射为 `stable`。如果项目另有通道约定，在生成 `channel` 时修改。示例只接受带小写 `v` 前缀的标签，项目使用裸版本号时同步调整标签检查和附件名，别给已发布的标签改名。模板要求 [GitHub Release 附件](https://docs.github.com/en/rest/releases/releases#get-a-release-by-tag-name) 有 SHA-256 `digest`，历史附件缺少该字段时，先接入项目可信的校验清单，避免跳过校验。[下载命令说明](https://cli.github.com/manual/gh_release_download)

```yaml
name: Sync release to DN7
on:
  release:
    types: [published]
  workflow_dispatch:
    inputs:
      tag:
        description: Existing release tag
        type: string
        required: true
  workflow_call:
    inputs:
      tag:
        type: string
        required: true
    secrets:
      DN7_DISTRIBUTION_KEY:
        required: true

permissions:
  contents: read

jobs:
  sync:
    runs-on: ubuntu-24.04
    timeout-minutes: 30
    concurrency:
      group: dn7-dist-${{ inputs.tag || github.event.release.tag_name }}
      cancel-in-progress: false
    env:
      PROJECT: my-app
      TAG: ${{ inputs.tag || github.event.release.tag_name }}
    steps:
      - name: Fetch and check the published assets
        id: assets
        shell: python
        env:
          GH_TOKEN: ${{ github.token }}
        run: |
          import hashlib, json, os, re, subprocess
          from pathlib import Path
          from urllib.parse import quote

          repo = os.environ["GITHUB_REPOSITORY"]
          tag = os.environ["TAG"]
          project = os.environ["PROJECT"]
          if not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?(?:\+[A-Za-z0-9.-]+)?", tag):
              raise SystemExit("Expected a vMAJOR.MINOR.PATCH release tag")
          api = f"repos/{repo}/releases/tags/{quote(tag, safe='')}"
          release = json.loads(subprocess.check_output(["gh", "api", api]))
          if release["tag_name"] != tag or release["draft"] or not release["published_at"]:
              raise SystemExit("Expected a published GitHub Release")
          channel = "preview" if release["prerelease"] else "stable"
          platforms = {}
          out = Path("dist")
          out.mkdir()  # Fresh job, no checkout or other build output.
          for system, cpu, ext in [
              ("windows", "x86_64", ".exe"),
              ("windows", "aarch64", ".exe"),
              ("linux", "x86_64", ""),
              ("linux", "aarch64", ""),
          ]:
              name = f"{project}-{tag}-{system}-{cpu}{ext}"
              matches = [a for a in release["assets"] if a["name"] == name]
              if len(matches) != 1 or matches[0]["state"] != "uploaded":
                  raise SystemExit(f"Missing or duplicate asset: {name}")
              asset = matches[0]
              subprocess.run(["gh", "release", "download", tag, "--repo", repo,
                              "--pattern", name, "--dir", str(out)], check=True)
              path = out / name
              h = hashlib.sha256()
              with path.open("rb") as file:
                  for chunk in iter(lambda: file.read(1024 * 1024), b""):
                      h.update(chunk)
              digest = "sha256:" + h.hexdigest()
              if path.stat().st_size != asset["size"] or digest != asset.get("digest"):
                  raise SystemExit(f"Missing digest or invalid asset: {name}")
              platforms[name] = {"os": system, "arch": cpu}
          with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as f:
              print("channel=" + channel, file=f)
              print("platforms=" + json.dumps(platforms, separators=(",", ":")), file=f)

      - name: Publish the complete version and verify each file signature
        id: publish
        uses: Digital-Network-7/DN7-Distribution@bfe0cff2205ee964d888e15324782721c76796b4 # v0.1.5 file signatures
        with:
          server: https://dist.dn7.cn
          expected-project: ${{ env.PROJECT }}
          api-key: ${{ secrets.DN7_DISTRIBUTION_KEY }}
          public-key: '0cb1d2202aefcf160317b9270706db522a0d50eff73bd68adfc89c3a0690f412'
          version: ${{ env.TAG }}
          channel: ${{ steps.assets.outputs.channel }}
          files: dist/**
          platforms: ${{ steps.assets.outputs.platforms }}
          replace-pending: 'false'
```

### 2.3 已有 CI 发布时，在原工作流的 `jobs:` 下追加

示例假定发布任务 ID 为 `publish`，工作流由版本标签推送触发。如果由主分支或手动任务创建 Release，应改用实际发布标签，例如 `${{ needs.publish.outputs.tag }}`，并确保上游已输出这个值。[GitHub 可复用工作流](https://docs.github.com/en/actions/how-tos/reuse-automations/reuse-workflows)

```yaml
  sync_dn7:
    needs: publish
    permissions:
      contents: read
    uses: ./.github/workflows/dn7-distribution.yml
    with:
      tag: ${{ github.ref_name }}
    secrets:
      DN7_DISTRIBUTION_KEY: ${{ secrets.DN7_DISTRIBUTION_KEY }}
```

- 上游仓库自用的 `sync-release.yml` 写有自己的项目和文件名，请使用本节模板。
- `server` 只填 HTTPS 站点根地址。`expected-project` 用于在传文件前核对 Key 所属项目。`public-key` 填 64 个小写十六进制字符的公钥，和 `key_id` 不同。
- `files: dist/**` 会去掉公共根目录 `dist/`。例如 `dist/bin/app.exe` 对应的 `platforms` 键是 `bin/app.exe`。只在专用的空目录中收集待发布文件。
- `platforms` 是 JSON 对象。建议每个可安装文件都显式写 `os`、`arch`。字段省略时按文件名独立推断，`null` 表示明确留空。查询时只匹配客户端指定的维度。通用说明文件可以用 `{"os":null,"arch":null}`。
- 发布后，Action 读取一份未筛选的固定版本 `manifest.json`，比对批次和本地制品，逐个验证文件摘要的签名。发布成功后的目录可从同一任务的 `${{ steps.publish.outputs.url }}` 取得。同步失败时只重跑同步任务，避免重新构建出不同字节。

<a id="platform"></a>

## 三、客户端检查更新

### 3.1 先确定目标平台和通道

优先使用**当前安装包的构建目标**。例如 Windows ARM 设备上运行的 x64 兼容版，通常应继续更新为 `windows/x86_64`。跨架构迁移需由项目单独决定。无法判断时提示用户选择，不自动猜测。

| 客户端或构建系统常见值 | API 规范值 |
|---|---|
| `win32`、`Windows`、`windows` | `windows` |
| `darwin`、`osx`、`macos` | `macos` |
| `linux` | `linux` |
| `amd64`、`x64`、`x86_64` | `x86_64` |
| `arm64`、`aarch64` | `aarch64` |
| `386`、`ia32`、`i686` | `x86` |
| `armv7`、`armv7l` | `arm` |

Rust 可读 `std::env::consts::{OS, ARCH}`，Go 可读 `runtime.GOOS/GOARCH`，Node 可读 `process.platform/arch`。显式发布和查询都使用规范小写值。完整列表见[平台字段](https://github.com/Digital-Network-7/DN7-Distribution/blob/main/API.md#文件平台)。

| 发布时的 `channel` | 查询入口 | 自动选版规则 |
|---|---|---|
| `stable` | `latest`，默认 | 该平台最高的正式版 |
| `stable` 或 `preview` | `preview` | 该平台正式版与预览版中版本号最高的一个 |
| `none` | 不参与 | 仍可访问固定版本地址 |

如果发布时省略 `channel`，服务按版本号中的 `alpha`、`beta`、`rc`、`dev`、`nightly` 等标记推断。推荐显式填写。采用 `v1.2.3` 或 `v1.2.3-rc.1` 等可解析的 [SemVer](https://semver.org/lang/zh-CN/) 标签。保留标签原文请求资源，比较时去掉可选的前缀 `v`。例如 `v1.10.0` 高于 `v1.9.0`。禁止用字符串排序。

### 3.2 选入口与筛选条件

公开入口以 `https://dist.dn7.cn` 为例。请求只使用 HTTPS，不带发布密钥。**自动更新优先同时传 `os` 和 `arch`**。下载站从内存快照查找适用版本，响应直接包含匹配文件和各自的签名。

| 用途 | 请求示例 |
|---|---|
| Linux x86_64 的最新正式版 | `GET /my-app/latest.json?os=linux&arch=x86_64` |
| Linux 适用的最高正式版或预览版 | `GET /my-app/preview.json?os=linux` |
| 指定版本下所有 ARM64 文件 | `GET /my-app/v1.2.3/manifest.json?arch=aarch64` |
| 指定版本下全部文件 | `GET /my-app/v1.2.3/manifest.json` |

- `latest.json` 和 `preview.json` 从高到低选择有匹配文件的版本。若 `v1.3.0` 只有 Windows，`v1.2.0` 有 Linux ARM64，Linux ARM64 查询可得到 `v1.2.0`。管理员锁定指针时只查询实际生效的版本，缺包返回 `404`。
- `manifest.json` 只查路径指定的版本。允许已发布的 `none` 版本，缺包不回退。
- 三个入口都可以省略平台条件，返回所选版本的全部文件。指定两项时，**同一文件**必须满足两项。某字段为 `null` 的文件只能匹配未指定该字段的查询。
- 版本号和路径中的每个片段按 UTF-8 做 URL 编码。构建元数据中的 `+` 编码为 `%2B`。例如 `v1.2.3+7` 的清单路径为 `/my-app/v1.2.3%2B7/manifest.json`。

**合并重复检查。** 启用公开 API 限流的站点默认按单个 IPv4 地址或 IPv6 `/64` 网段每秒补充 20 次请求额度，最多积攒 50 次，全站默认不限。所有项目的三个查询入口和公钥集共用限额。GET、HEAD 都计数，返回 `204` 或参数错误也会消耗额度。共用出口的客户端宜错开检查时间。

### 3.3 读取筛选结果

下面是指定 `os=linux&arch=x86_64` 的 `200` 示例。示例签名为占位文本，实际响应必须使用真实签名。

```json
{
  "version": "v1.2.3",
  "files": [
    {
      "url": "/my-app/v1.2.3/my-app-v1.2.3-linux-x86_64",
      "bytes": 3,
      "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
      "signature": "<Base64>"
    }
  ]
}
```

- `url` 始终以站点根路径 `/` 开头，包含选中的固定版本。用可信站点地址解析，保留原始转义，不用字符串猜测文件名。
- `files` 中省略请求已指定的维度。只传 `os` 时每个文件额外含 `arch`，只传 `arch` 时额外含 `os`。无筛选时两者都在，未标注的值为 `null`。双维查询不返回这两个字段。
- `files` 可能有多项，例如同一平台同时发布 ZIP 和安装器。使用项目定义的包型、libc、文件名等规则选择唯一目标。无法唯一确定时提示选择或停止自动更新。
- `200` 并不等于有更新。用项目的版本策略比较候选版本和本地版本，默认只升不降。版本相同但摘要不同应提示排查。通道、发布时间等管理信息由发布 API 提供。

### 3.4 使用 `installed_sha256` 减少重复响应

首次检查或无法确定已安装制品的摘要时省略此参数。后续检查可传**当前安装的那个发布文件**的 SHA-256，使用 64 个小写十六进制字符。

```sh
# 示例使用假定的本地摘要。替换成实际已安装制品的摘要。
installed_sha256=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
curl -i --get 'https://dist.dn7.cn/dn7-distribution/latest.json' \
  --data-urlencode 'os=linux' --data-urlencode 'arch=x86_64' \
  --data-urlencode "installed_sha256=$installed_sha256"
```

| HTTP 状态 | 客户端行为 |
|---|---|
| `204 No Content` | 选中版本仅有一个匹配文件，且摘要和本地一致。直接结束本次检查，没有正文可解析。版本标签可能已变化 |
| `200 OK` | 读取 `version` 和 `files`。省略摘要、内容不一致或匹配多个文件都会返回 `200`。客户端自行决定是否更新 |
| `404` / `410` | 没有可用版本或匹配文件 / 指定版本已下架。保留现有程序 |
| `422` | 检查参数名称、重复项、空值、平台规范名和摘要格式 |
| `429 Too Many Requests` | 按 `Retry-After` 指定的秒数等待后重试。连续受限时延长间隔，达到重试上限则保留当前安装，稍后再检查 |

直接运行的独立程序可以对当前可执行文件计算摘要。安装器或压缩包在安装时会改变文件形态，应在**验签且安装成功后**保存原始安装包的 SHA-256。下载失败、安装中断或回退时不要记录候选包的摘要。若项目只切换版本标签也需要更新界面，可省略摘要以获取标签。

<a id="verify"></a>

## 四、下载与签名校验

**签名证明文件内容曾被站点签发。** 每个文件的 `signature` 使用标准 Base64（带填充）编码，解码后为 64 字节 Ed25519 签名。签名消息为文件 SHA-256 的 **32 个原始字节**。本协议使用普通 Ed25519 验证这 32 字节，不对十六进制字符串或 JSON 验签。

项目、版本、通道、平台、URL 和更新时效依赖可信 HTTPS 站点。文件签名本身无法证明哪个版本最新，无法阻止旧文件被重复提供，也不能认证一个已签名文件与某个项目或版本的归属。客户端应固定站点和公钥，限制允许的下载路径，保留本地防降级策略。

1. **检查响应。** 先处理 `204`，仅在 `200` 时读 JSON。固定版本应与请求原文一致。检查文件大小、摘要格式和平台条件。拒绝空列表、重复路径、越界路径、跨域地址及意外重定向。
2. **选择下载。** 已有一份查询结果即可，选择唯一目标并直接下载其 `url`。不再获取第二份清单或额外的签名文件。设置超时、下载大小上限，写入受控临时目录。
3. **校验文件。** 流式计算字节数和 SHA-256。长度及小写十六进制摘要必须匹配 JSON。用固定公钥、计算出的 32 字节摘要和 Base64 解码得到的签名执行 Ed25519 验证。缺少签名或任意校验失败都应删除临时文件并停止更新。
4. **交付安装。** 仅将通过校验的文件交给已有安装流程，继续执行项目要求的系统代码签名等检查。安装成功后再记录本次实际使用的摘要。

<a id="demo"></a>

## 五、可运行示例

### 5.1 在空目录里跑通客户端

这是独立的联调工具，方便对照任意语言实现。需要 Node.js 24 和 [semver 7](https://github.com/npm/node-semver)。它使用 [Node.js 内置 Ed25519 验签](https://nodejs.org/docs/latest-v24.x/api/crypto.html#cryptoverifyalgorithm-data-key-signature-callback)，固定第一节的站点公钥。示例只保存验证通过的临时文件，不安装或执行任何下载内容。

将下方代码保存为 `check-dn7.cjs`。示例使用 `项目目录 系统 架构 入口 已安装版本 [已安装制品的 SHA-256] [--download]`。入口可为 `latest`、`preview` 或指定的 SemVer 标签。用 `-` 省略某个筛选维度，发往站点的 HTTP 请求不会包含该参数。请在站点已切换到文件签名协议后运行。

```sh
npm install --ignore-scripts --save-exact semver@7

# 模拟首次检查。下载模式只在有更高版本、双维筛选且唯一匹配时保存文件。
node check-dn7.cjs dn7-distribution linux aarch64 preview v0.1.3
node check-dn7.cjs dn7-distribution linux x86_64 latest v0.1.3 --download

# 只列出 Linux 文件，或查看固定版本中所有 x86_64 文件
node check-dn7.cjs dn7-distribution linux - preview v0.1.3
node check-dn7.cjs dn7-distribution - x86_64 v0.1.4 v0.1.3

# 模拟已安装 v0.1.4 的 Linux x86_64 原件
node check-dn7.cjs dn7-distribution linux x86_64 latest v0.1.4 \
  e8c8691dca3b5c6957e7e6e2a9b752358161e4c1bfaf1ba283cf86cbf459a315
```

示例遇到 `429` 最多重试三次，依次等待 1、2、4 秒。若 `Retry-After` 要求等待更久，则按其秒数等待。超过 60 秒或格式无效时结束本次检查。

`204` 时打印 `Installed file unchanged`。`200` 时列出版本、是否较新和匹配路径。仅下载模式会对实际文件做验签，成功输出 `Verified file` 和该制品的摘要。文件名为 `payload`，验证后可删除临时目录。接入时请从当前应用读取项目、平台、版本及实际安装包摘要。

<details>
<summary>展开 check-dn7.cjs 完整源码</summary>

```js
// check-dn7.cjs — Node.js 24, semver 7
const assert = require('node:assert/strict')
const { createHash, createPublicKey, verify } = require('node:crypto')
const { createWriteStream } = require('node:fs')
const { mkdtemp, rename, rm } = require('node:fs/promises')
const { tmpdir } = require('node:os')
const { join } = require('node:path')
const { pipeline } = require('node:stream/promises')
const { setTimeout: sleep } = require('node:timers/promises')
const semver = require('semver')

const origin = 'https://dist.dn7.cn'
const pin = '0cb1d2202aefcf160317b9270706db522a0d50eff73bd68adfc89c3a0690f412'
const key = createPublicKey({ format:'jwk', key:{
  kty:'OKP', crv:'Ed25519', x:Buffer.from(pin, 'hex').toString('base64url')
}})
const encode = s => encodeURIComponent(s).replace(/[!'()*]/g,
  c => '%' + c.charCodeAt(0).toString(16).toUpperCase())
const isHash = s => typeof s === 'string' && /^[a-f0-9]{64}$/.test(s)

async function request(url, artifact = false) {
  for (let attempt = 0; ; attempt++) {
    const response = await fetch(url, { redirect:'error', cache:'no-store',
      signal:AbortSignal.timeout(artifact ? 600000 : 15000), headers:{'Accept-Encoding':'identity'} })
    if (response.status === 200 || (!artifact && response.status === 204)) return response
    await response.body?.cancel()
    if (response.status !== 429 || attempt >= 3) throw Error('HTTP ' + response.status)
    const seconds = Number(response.headers.get('Retry-After') ?? 1)
    if (!Number.isSafeInteger(seconds) || seconds < 0 || seconds > 60) throw Error('HTTP 429')
    await sleep(Math.max(seconds, 2 ** attempt) * 1000)
  }
}

async function readJSON(response) {
  const chunks = []
  let length = 0
  for await (const b of response.body) {
    length += b.length
    assert(length <= 16 * 1024 * 1024, 'metadata too large')
    chunks.push(b)
  }
  return JSON.parse(Buffer.concat(chunks).toString('utf8'))
}

function checkFile(file, base, params) {
  assert(typeof file.url === 'string' && file.url.startsWith(base))
  for (const segment of file.url.slice(base.length).split('/')) {
    const part = decodeURIComponent(segment)
    assert(part && part !== '.' && part !== '..' && !/[\/\\\x00-\x1f\x7f]/.test(part))
    assert.equal(encode(part), segment)
  }
  for (const field of ['os','arch']) {
    if (params.has(field)) assert(!Object.hasOwn(file, field))
    else assert(file[field] === null || typeof file[field] === 'string')
  }
  assert(Number.isSafeInteger(file.bytes) && file.bytes >= 0 && file.bytes <= 64 * 1024 ** 3)
  assert(isHash(file.sha256))
  assert(typeof file.signature === 'string' && file.signature.length === 88)
  const sig = Buffer.from(file.signature, 'base64')
  assert(sig.length === 64 && sig.toString('base64') === file.signature)
}

async function fetchFile(file) {
  const dir = await mkdtemp(join(tmpdir(), 'dn7-verified-'))
  const part = join(dir, 'payload.part')
  const dest = join(dir, 'payload')
  try {
    const h = createHash('sha256')
    let size = 0
    const response = await request(new URL(file.url, origin), true)
    await pipeline(response.body, async function* (source) {
      for await (const b of source) {
        size += b.length
        assert(size <= file.bytes)
        h.update(b)
        yield b
      }
    }, createWriteStream(part, { flags:'wx', mode:0o600 }))
    const digest = h.digest()
    assert.equal(size, file.bytes)
    assert.equal(digest.toString('hex'), file.sha256)
    assert(verify(null, digest, key, Buffer.from(file.signature, 'base64')), 'bad file signature')
    await rename(part, dest)
    console.log('Verified file:', dest)
    console.log('Artifact SHA-256:', file.sha256)
  } catch (error) {
    await rm(dir, { recursive:true, force:true })
    throw error
  }
}

async function run() {
  const args = process.argv.slice(2)
  const download = args.at(-1) === '--download'
  if (download) args.pop()
  assert(args.length === 5 || args.length === 6)
  const [project, system, cpu, target, current, installed] = args
  const pointer = ['latest', 'preview'].includes(target)
  assert(/^[a-z0-9-]+$/.test(project) && semver.valid(current))
  if (!pointer) assert(semver.valid(target))
  if (download) assert(system !== '-' && cpu !== '-', 'Specify both OS and architecture')

  const root = '/' + project + '/'
  const api = new URL(root + (pointer ? target + '.json' : encode(target) + '/manifest.json'), origin)
  if (system !== '-') api.searchParams.set('os', system)
  if (cpu !== '-') api.searchParams.set('arch', cpu)
  if (installed !== undefined) {
    assert(isHash(installed), 'Expected lowercase SHA-256')
    api.searchParams.set('installed_sha256', installed)
  }

  const response = await request(api)
  if (response.status === 204) {
    assert(installed, 'Unexpected 204')
    console.log('Installed file unchanged')
    return
  }
  const data = await readJSON(response)
  assert(typeof data.version === 'string' && semver.valid(data.version))
  if (!pointer) assert.equal(data.version, target)
  assert(Array.isArray(data.files) && data.files.length > 0)
  const base = root + encode(data.version) + '/'
  for (const file of data.files) checkFile(file, base, api.searchParams)
  const paths = data.files.map(f => f.url)
  assert.equal(new Set(paths).size, paths.length)
  const newer = semver.gt(data.version, current)
  console.log({ version:data.version, newer, paths })
  if (newer && download) {
    assert.equal(data.files.length, 1, 'Define an explicit package selection rule')
    await fetchFile(data.files[0])
  }
}
run().catch(e => { console.error('Update stopped:', e.message); process.exitCode = 1 })
```

</details>

### 5.2 用 DN7-Distribution CLI 离线复核

使用支持文件签名协议的 [DN7-Distribution CLI](https://github.com/Digital-Network-7/DN7-Distribution/releases)。将第一节中已核对的公钥集保存为 `keys.json`。

```text
dn7-distribution verify --public-key keys.json mirror <project> <latest|preview|version> [--platform <os|-> <arch|->]
```

保存**一份查询 JSON 和它列出的所有文件**。获取离线校验材料时省略 `installed_sha256`，确保取得正文。根据实际查询选择下表的一行即可。

| 查询（省略项目目录） | JSON 存放路径 |
|---|---|
| `latest.json` | `mirror/<project>/latest.json` |
| `latest.json?os=linux&arch=x86_64` | `mirror/<project>/latest.linux.x86_64.json` |
| `preview.json?os=linux` | `mirror/<project>/preview.linux.-.json` |
| `latest.json?arch=x86_64` | `mirror/<project>/latest.-.x86_64.json` |
| `<version>/manifest.json` | `mirror/<project>/<version>/manifest.json` |
| `<version>/manifest.json?os=linux&arch=x86_64` | `mirror/<project>/manifest@<version>.linux.x86_64.json` |

实际文件按 `url` 对应的项目、版本和文件相对路径放置。逐段解码，拒绝越界路径。例中 `latest` 返回 `v1.2.3`，唯一匹配文件在版本根目录。

```text
keys.json
mirror/my-app/
├── latest.linux.x86_64.json
└── v1.2.3/
    └── my-app-v1.2.3-linux-x86_64
```

```sh
dn7-distribution verify --public-key keys.json mirror my-app latest \
  --platform linux x86_64
```

未筛选时省略 `--platform`。单维筛选时用 `-` 占据未指定的位置，两个位置不能同时为 `-`。检查退出码。离线校验检查本地文件与签名，无法判断远端是否有更新。请保管好通过 HTTPS 获取的 JSON，避免误用其他版本的文件。

<a id="tests"></a>

## 六、验收和排错

### 接入项目应补的测试

- [ ] 发布正式版和预览版，核实通道、原始标签及平台映射。测试附件缺失、摘要错误和草稿，确认在上传前失败。
- [ ] 使用原标签、原 Key、相同批次参数和原件重复同步，确认没有新增版本。核对站点文件和 GitHub Release 原件逐字节一致。
- [ ] 覆盖项目支持的系统和架构，确认缺包时自动选版可回退，手动锁定目标缺包返回 `404`。固定版本查询覆盖 `none` 和缺包不回退。
- [ ] 三个入口各测无筛选、仅系统、仅架构和双维查询，核对已选维度省略、未选维度保留及 `null` 处理。查询时不额外请求第二份元数据。
- [ ] 唯一文件摘要相同返回 `204`，不解析正文、不下载文件。省略摘要、摘要不同或多文件匹配时返回 `200`。覆盖非法、重复摘要返回 `422`。
- [ ] 模拟查询返回 `429` 后恢复，检查重试至少等待 `Retry-After` 指定的秒数。持续限流时确认客户端按上限停止重试。
- [ ] 验证 `v1.10.0 > v1.9.0`，旧版本不降级。同一版本不同摘要需排查。下载或安装失败不能更新本地安装摘要。
- [ ] 使用测试夹具模拟错误公钥、错误签名、摘要不符、截断下载、越界路径和跨域地址。均须停止安装，清理临时文件，保留现有程序。离线校验覆盖平台省略和缺失文件。
- [ ] 将最终映射、接入配置、检查命令和回退方式写入目标仓库 README。说明哪些步骤使用模拟数据、临时站或真实 Release。

### 常见故障

| 现象 | 优先处理 |
|---|---|
| Release 已发布，但同步任务没运行 | 检查 `GITHUB_TOKEN` 的触发限制、`needs` 任务名与标签来源。可使用手动补传入口 |
| `Invalid platforms path` | `platforms` 使用去掉公共根目录后的相对路径，检查大小写、扩展名及嵌套目录 |
| 发布返回 `401/403` 或项目不匹配 | 检查仓库 Secret 名、Key 所属项目、启用状态和 `upload/publish` 权限。不要在日志中输出密钥 |
| 发布返回 `409` | 先查版本是否已发布。同一 Key 可续传一致的待发布批次。仅当确认旧任务结束且需要替换自己未发布的批次时，才用 `replace-pending: 'true'`。已发布版本不可覆盖或补文件，改用新版本号 |
| 发布后验签失败 | 先检查站点和 Action 的协议是否一致，再核对公钥和批次。若新版同步先于站点升级，待升级后用原件重跑同步任务。已发布版本无需下架、重建或重新打包 |
| 查询返回 `422` | 仅允许可选的 `os`、`arch`、`installed_sha256`，每项最多一次。检查空值、大小写、摘要长度和多余参数 |
| 查询返回 `404` 或下载返回 `410` | `404` 表示当前没有可提供的匹配记录，也可能是项目已停用或锁定版本缺包。`410` 表示版本已下架。保留当前安装，稍后重新查询 |
| `429`、超时或 `5xx` | 遵循 `Retry-After`，有限退避重试。校验失败或下载不完整时不得安装 |

相关实现见 [API 说明](https://github.com/Digital-Network-7/DN7-Distribution/blob/main/API.md) · [发布 Action](https://github.com/Digital-Network-7/DN7-Distribution/blob/main/action/publish.cjs) · [离线文件校验](https://github.com/Digital-Network-7/DN7-Distribution/blob/main/src/verify_platform.rs)。发布时以固定的提交为准。
