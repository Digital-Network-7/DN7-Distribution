# DN7-Distribution 接入指南

面向接入项目的 Codex 和维护者，适用 **DN7-Distribution v0.1.4 · API v1 · 签名格式 1**。目标站点为 [dist.dn7.cn](https://dist.dn7.cn/)。本文可以单独复制到其他仓库，无需取得分发站源码或服务器权限。

> **给 Codex 的任务**
>
> 在当前仓库接入 DN7-Distribution。先读项目约定、版本来源、现有 Release 工作流、各平台制品清单和更新入口。保留现有构建和安装方式。让 GitHub Release 发布成功后把全部目标文件原样同步一次。客户端按安装包目标平台查询更新，验证平台指针、完整清单和下载文件，通过后交给原有安装流程。按本文的验收清单补测试。完成时列出改动、平台映射、需要维护者配置的项目和实际验证结果。若本次只授权开发，使用临时项目或测试夹具验收，不向正式目录发测试版。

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

模板使用 GitHub 托管的 Ubuntu、Python 3 和 GitHub CLI。替换 `PROJECT`、文件名公式和目标列表。只发布 Linux 的项目删掉两个 Windows 条目。附件名无需改成示例格式，但要匹配实际 GitHub Release。不同版本支持的平台不同时，按该版本的发布计划列出预期附件，避免把意外缺包当作成功。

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

      - name: Publish the complete version and verify its manifest
        id: publish
        uses: Digital-Network-7/DN7-Distribution@9cc75a677e895c171c11aa3eb971dd4bc5420722 # v0.1.3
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

- `uses` 固定到[官方 Action 的 v0.1.3 提交](https://github.com/Digital-Network-7/DN7-Distribution/blob/9cc75a677e895c171c11aa3eb971dd4bc5420722/action.yml)。该发布 Action 兼容 v0.1.4 服务。上游仓库自用的 `sync-release.yml` 写有自己的项目和文件名，请使用本节模板。
- `server` 只填 HTTPS 站点根地址。`expected-project` 用于在传文件前核对 Key 所属项目。`public-key` 填 64 个小写十六进制字符的公钥，和 `key_id` 不同。
- `files: dist/**` 会去掉公共根目录 `dist/`。例如 `dist/bin/app.exe` 对应的 `platforms` 键是 `bin/app.exe`。只在专用的空目录中收集待发布文件。
- `platforms` 是 JSON 对象。建议每个可安装文件都显式写 `os`、`arch`。字段省略时按文件名独立推断，`null` 表示明确留空。查询时只匹配客户端指定的维度。通用说明文件可以用 `{"os":null,"arch":null}`。
- Action 会核对批次、签名清单和本地文件。发布成功后的目录可从同一任务的 `${{ steps.publish.outputs.url }}` 取得。同步失败时只重跑同步任务，避免重新构建出不同字节。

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

Rust 可读 `std::env::consts::{OS, ARCH}`，Go 可读 `runtime.GOOS/GOARCH`，Node 可读 `process.platform/arch`。显式发布和查询都使用规范小写值。完整列表见[平台字段](https://github.com/Digital-Network-7/DN7-Distribution/blob/v0.1.4/API.md#文件平台)。

| 发布时的 `channel` | 指针名 `name` | 自动选版规则 |
|---|---|---|
| `stable` | `latest`，默认 | 该平台最高的正式版 |
| `stable` 或 `preview` | `preview` | 该平台正式版与预览版中版本号最高的一个 |
| `none` | 不参与 | 仍可访问固定版本地址 |

如果发布时省略 `channel`，服务按版本号中的 `alpha`、`beta`、`rc`、`dev`、`nightly` 等标记推断。推荐显式填写。采用 `v1.2.3` 或 `v1.2.3-rc.1` 等可解析的 [SemVer](https://semver.org/lang/zh-CN/) 标签。保留标签原文请求资源，比较时去掉可选的前缀 `v`。例如 `v1.10.0` 高于 `v1.9.0`。禁止用字符串排序。

### 3.2 选入口与筛选条件

公开请求的站点根地址为 `https://dist.dn7.cn`。客户端不带发布密钥。**自动更新默认同时传 `os` 和 `arch`**，只列举某个系统或架构的文件时可以只传一项。

| 入口 | 不带参数 | 带平台参数 |
|---|---|---|
| `/{project}/latest.json` | 项目正式版指针，`type=pointer` | 正式版平台指针，`type=resolution`，`name=latest` |
| `/{project}/preview.json` | 项目预览指针，`type=pointer` | 正式版或预览版平台指针，`type=resolution`，`name=preview` |
| `/{project}/{version}/manifest.json` | 完整原版清单，`type=manifest` | 该版本的筛选清单，`type=filtered_manifest` |

三个入口都支持四种请求。以下用 `latest.json` 举例，其余两个入口遵循相同规则。

| 查询 | 返回范围 |
|---|---|
| 无参数 | 原始指针或完整清单，不做平台筛选 |
| `?os=linux` | 所有 Linux 文件，包括架构为空的文件 |
| `?arch=x86_64` | 所有 x86_64 文件，包括系统为空的文件 |
| `?os=linux&arch=x86_64` | 同时满足两项的文件 |

只比较传入的维度。文件字段为 `null` 时，不能匹配该维度的指定值。HTTP 请求省略不筛选的参数。空值、重复参数、未知参数或不规范的值返回 `422`，没有匹配结果返回 `404`。

**获取签名时保留正文的全部查询参数。** 在问号前给 `.json` 追加 `.sig`，也可把 `.json` 替换为 `.sig`。无参数时签名也不带参数。

```http
GET /{project}/latest.json?os=linux&arch=x86_64
GET /{project}/latest.json.sig?os=linux&arch=x86_64
GET /{project}/latest.sig?os=linux&arch=x86_64

GET /{project}/preview.json?os=linux
GET /{project}/preview.json.sig?os=linux

GET /{project}/{version}/manifest.json?arch=x86_64
GET /{project}/{version}/manifest.json.sig?arch=x86_64

GET /{project}/{version}/manifest.json
GET /{project}/{version}/manifest.json.sig
```

- **自动选版**按通道从高到低查找首个有匹配文件的版本，只返回该版本的匹配文件。例如 `v1.3.0` 只有 Windows，`v1.2.0` 有 Linux ARM64，Linux ARM64 客户端可以取得 `v1.2.0`。手动锁定时只检查该指针实际生效的版本，缺包返回 `404`。
- **固定版本**按版本原文查询，包括 `channel=none` 的已发布版本。缺包返回 `404`，不回退到其他版本。
- **选择安装包**还需考虑包型、libc、CPU 指令集等。按项目的相对路径规则唯一匹配，不能默认使用 `files[0]`。单维筛选可能跨系统或架构，自动安装前须确认完整目标平台。通用资源可从已验证的完整清单按路径另行选取。

### 3.3 读取筛选结果

两种筛选正文都有 `project`、`version`、`channel`、`os`、`arch`、`manifest_url`、`manifest_sha256` 和 `files`。顶层 `os`、`arch` 表示请求条件，未指定的维度为 JSON `null`。`files` 每项含 `path`、`bytes`、`sha256`、`os`、`arch`、`url`，其中平台值是该文件的实际标注。`manifest_url` 始终指向**不带参数的完整原版清单**，`manifest_sha256` 是其原始字节的摘要。

| 类型 | 专有字段 | 校验重点 |
|---|---|---|
| `resolution` | `name`、`sequence`、`expires` | 核对指针名、分类、序号和到期时间 |
| `filtered_manifest` | `published_at` | 核对所请求的原始版本号和发布时间。无 `name`、`sequence`、`expires` |

公开示例为 [Linux x86_64 平台指针](https://dist.dn7.cn/dn7-distribution/latest.json?os=linux&arch=x86_64) 和[对应签名](https://dist.dn7.cn/dn7-distribution/latest.json.sig?os=linux&arch=x86_64)。以下命令只查看字段，安装前仍须执行第四节的校验。

```sh
curl -fsS 'https://dist.dn7.cn/dn7-distribution/latest.json?os=linux&arch=x86_64' \
  | jq '{type, project, version, channel, name, os, arch, sequence, expires, manifest_url, manifest_sha256, files}'
```

<a id="verify"></a>

## 四、下载与签名校验

客户端应复用当前项目的 HTTP、SemVer 和 Ed25519 库。**先验签，再使用远端提供的地址。** 使用 HTTPS，限制超时和响应大小，只允许配置的站点源。`dist.dn7.cn` 返回 HTTPS 绝对地址。自建站未配置 `public_origin` 时，按固定站点根地址解析 `/` 开头的路径并再次检查同源。禁止任意跨域跳转。

1. **验证原始正文。** 保存响应的原始 JSON 字节，获取对应的 JSON 签名信封。按 `key_id` 从预置信任集合选择唯一公钥。公钥是十六进制编码的 32 字节，`key_id` 等于原始公钥字节的 SHA-256 小写十六进制。将信封的 `signature` 解码为 64 字节，使用标准 Ed25519 验证原始正文。不要重新序列化 JSON、补换行或对正文先取 SHA-256。核对公钥、信封、正文的 `format=1`、`algorithm=Ed25519` 和 `key_id`。
2. **核对请求。** 依据第三节核对 `type` 和 `project`。筛选时逐项核对 `os`、`arch`，包括未指定维度的 `null`。固定版本要求 `version` 和请求完全一致，允许 `stable`、`preview`、`none`。指针须核对 `name`，`latest` 只允许正式版，`preview` 允许正式版和预览版。无参数指针的分类从完整清单取得。
3. **仅对指针检查时效。** 用可信时钟验证 `expires > 当前 Unix 秒`。按 `(站点, project, name, os, arch)` 分别保存已验证的最高整数 `sequence`，未指定维度记为 `null`。拒绝更小值，相等允许重试，首次可用 0。固定版本没有序号或有效期，不能用它判断哪个版本最新。
4. **独立验证完整清单。** 对筛选结果，确认 `manifest_url` 恰为本站 `/{project}/{version}/manifest.json`，没有查询参数。无参数指针按项目和版本构造此地址。取完整清单的原始字节，核对 `manifest_sha256`，再用 `manifest.json.sig` 按步骤 1 独立验签。要求 `type=manifest`，核对项目、版本和分类。固定版本筛选还须核对 `published_at`（Unix 秒）。直接请求无参数完整清单时，对其本身验签并核对项目和固定版本。
5. **复算文件集合。** 仅按请求指定的维度筛选完整清单，确认与筛选正文的文件集合完全一致，逐项核对 `path/bytes/sha256/os/arch`。`url` 必须对应固定版本目录及逐段编码的文件路径。拒绝重复路径、绝对路径、空路径段、`.`、`..`、反斜杠或越界目标。
6. **决定是否更新。** 仅当候选版本严格高于已安装版本时提示更新。版本较低可能由锁定、切换通道或下架导致，不自动降级。新序号也可能只是续签或修改分类。若从预览转为正式时版本号不变，依照项目策略更新显示状态，不重复安装相同文件。
7. **下载到临时文件。** 只使用已校验的唯一目标 `url`，流式累计实际长度和 SHA-256，超出声明长度立即中止。完成后两项必须匹配。使用指针时再复核有效期和序号。失败删除临时文件，保留当前程序。通过后原子移动到待安装目录，按平台要求复核系统代码签名并调用项目已有安装流程。不要直接覆盖正在运行的文件。
8. **仅对指针持久化序号。** 检查模式在元数据完整验证后、下载模式在目标文件也通过后，原子保存最高已验证序号。并发任务写入前重新核对，禁止较旧响应覆盖新状态。失败不推进序号。若检查与下载分开执行，下载时重新确认有效期和序号。

服务端更改分类或平台信息时会重新签名。两次请求刚好跨过签名切换时，丢弃整组结果，从最初的查询开始有限重试。仍然失败就停止更新，不能降级到只检查文件摘要。

<a id="demo"></a>

## 五、可运行示例

### 5.1 在空目录里跑通客户端

这是独立的联调工具，方便对照任意语言实现。需要 Node.js 24 和 [semver 7](https://github.com/npm/node-semver)。它使用 [Node.js 内置 Ed25519 验签](https://nodejs.org/docs/latest-v24.x/api/crypto.html#cryptoverifyalgorithm-data-key-signature-callback)，固定第一节的站点公钥。示例只保存验证通过的临时文件，不安装或执行任何下载内容。

将下方代码保存为 `check-dn7.cjs`。自动更新使用 `项目目录 系统 架构 指针名 已安装版本 已验证最高序号 [--download]`，仅首次检查传 `0`。本示例适用于 SemVer 项目。查固定版本时以原始标签替换指针名，并省略序号。只查一个维度时另一个位置写 `-`，示例会从 HTTP 查询中去掉该项。示例专用于筛选请求，两个位置不能同时为 `-`。

```sh
npm install --ignore-scripts --save-exact semver@7

# 常规更新，分别模拟两个平台的第一次检查
node check-dn7.cjs dn7-distribution linux aarch64 preview v0.1.3 0
node check-dn7.cjs dn7-distribution linux x86_64 latest v0.1.3 0 --download

# 只列出 Linux 文件，或查看固定版本中所有 x86_64 文件
node check-dn7.cjs dn7-distribution linux - preview v0.1.3 0
node check-dn7.cjs dn7-distribution - x86_64 v0.1.4 v0.1.3
```

检查成功会列出 `version`、`newer` 和 `paths`。指针查询还会输出 `Verified sequence`，由接入项目按第四节持久化。下载模式要求同时指定系统和架构且仅匹配一个文件。版本较新且文件校验通过时输出 `Verified file`。文件名为 `payload`，验证结束后可删除该临时目录。实际接入时，把示例中的项目、架构和本地版本换成当前应用读取的值。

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
const semver = require('semver')

const origin = 'https://dist.dn7.cn'
const pin = '0cb1d2202aefcf160317b9270706db522a0d50eff73bd68adfc89c3a0690f412'
const sha = b => createHash('sha256').update(b).digest('hex')
const rawKey = Buffer.from(pin, 'hex')
const keyId = sha(rawKey)
const key = createPublicKey({ format:'jwk', key:{
  kty:'OKP', crv:'Ed25519', x:rawKey.toString('base64url')
}})
const encode = s => encodeURIComponent(s).replace(/[!'()*]/g,
  c => '%' + c.charCodeAt(0).toString(16).toUpperCase())

async function get(url, timeout = 15000) {
  const res = await fetch(url, { redirect:'error', cache:'no-store',
    signal:AbortSignal.timeout(timeout), headers:{'Accept-Encoding':'identity'} })
  if (res.status !== 200) throw Error('HTTP ' + res.status)
  return res.body
}
async function metadata(url) {
  const chunks = []
  let length = 0
  for await (const b of await get(url)) {
    length += b.length
    assert(length <= 16 * 1024 * 1024, 'metadata too large')
    chunks.push(b)
  }
  return Buffer.concat(chunks)
}
async function signed(url, sigUrl, type, digest) {
  const [raw, envelope] = await Promise.all([metadata(url), metadata(sigUrl)])
  if (type === 'manifest') assert.equal(sha(raw), digest)
  const sig = JSON.parse(envelope)
  const headerOK = x => x.format === 1 && x.algorithm === 'Ed25519' && x.key_id === keyId
  assert(headerOK(sig) && typeof sig.signature === 'string' && /^[a-f0-9]{128}$/.test(sig.signature))
  assert(verify(null, raw, key, Buffer.from(sig.signature, 'hex')), 'bad signature')
  const doc = JSON.parse(raw)
  assert(headerOK(doc) && doc.type === type)
  return doc
}

async function run() {
  const args = process.argv.slice(2)
  const download = args.at(-1) === '--download'
  if (download) args.pop()
  const [project, system, cpu, target, current, floor] = args
  const pointer = ['latest', 'preview'].includes(target)
  assert.equal(args.length, pointer ? 6 : 5)
  assert(/^[a-z0-9-]+$/.test(project) && semver.valid(current))
  if (pointer) assert(/^\d+$/.test(floor) && Number.isSafeInteger(Number(floor)))
  else assert(semver.valid(target))
  const os = system === '-' ? null : system
  const arch = cpu === '-' ? null : cpu
  assert(os || arch, 'Specify at least one platform dimension')
  if (download) assert(os && arch, 'Specify both OS and architecture to download')

  const root = origin + '/' + project + '/'
  const api = root + (pointer ? target + '.json' : encode(target) + '/manifest.json')
  const params = new URLSearchParams()
  if (os !== null) params.set('os', os)
  if (arch !== null) params.set('arch', arch)
  const q = '?' + params
  const d = await signed(api + q, api + '.sig' + q,
    pointer ? 'resolution' : 'filtered_manifest')
  assert(d.project === project && d.os === os && d.arch === arch)
  assert(semver.valid(d.version))
  const fresh = () => !pointer || (Number.isSafeInteger(d.expires) && d.expires > Date.now() / 1000)
  if (pointer) {
    assert.equal(d.name, target)
    assert(d.channel === 'stable' || (target === 'preview' && d.channel === 'preview'))
    assert(Number.isSafeInteger(d.sequence) && d.sequence >= Number(floor))
    assert(fresh())
  } else {
    assert.equal(d.version, target)
    assert(['stable', 'preview', 'none'].includes(d.channel))
    assert(Number.isSafeInteger(d.published_at))
    for (const k of ['name', 'sequence', 'expires']) assert(!Object.hasOwn(d, k))
  }

  const base = root + encode(d.version) + '/'
  assert.equal(d.manifest_url, base + 'manifest.json')
  const m = await signed(d.manifest_url, d.manifest_url + '.sig', 'manifest', d.manifest_sha256)
  assert(m.project === project && m.version === d.version && m.channel === d.channel)
  if (!pointer) assert.equal(m.published_at, d.published_at)
  assert(Array.isArray(m.files) && Array.isArray(d.files) && d.files.length > 0)
  assert.equal(new Set(m.files.map(f => f.path)).size, m.files.length)
  const selected = f => (os === null || f.os === os) && (arch === null || f.arch === arch)
  const matches = new Map(m.files.filter(selected).map(f => [f.path, f]))
  assert.equal(matches.size, d.files.length)
  for (const f of d.files) {
    const entry = matches.get(f.path)
    assert(entry && f.bytes === entry.bytes && f.sha256 === entry.sha256)
    for (const k of ['os', 'arch']) {
      assert(f[k] === null || typeof f[k] === 'string')
      assert.equal(f[k], entry[k])
    }
    assert(Number.isSafeInteger(f.bytes) && f.bytes >= 0)
    assert(typeof f.sha256 === 'string' && /^[a-f0-9]{64}$/.test(f.sha256))
    const parts = f.path.split('/')
    assert(parts.every(p => p && p !== '.' && p !== '..' && !/[\\\x00-\x1f\x7f]/.test(p)))
    assert.equal(f.url, base + parts.map(encode).join('/'))
    matches.delete(f.path)
  }
  assert.equal(matches.size, 0)
  assert(fresh())
  const newer = semver.gt(d.version, current)
  console.log({ version:d.version, newer, paths:d.files.map(f => f.path) })
  if (newer && download) {
    assert.equal(d.files.length, 1, 'Define an explicit package selection rule')
    const [file] = d.files
    const dir = await mkdtemp(join(tmpdir(), 'dn7-verified-'))
    const part = join(dir, 'payload.part')
    const dest = join(dir, 'payload')
    try {
      let size = 0
      const h = createHash('sha256')
      const body = await get(file.url, 600000)
      await pipeline(body, async function* (source) {
        for await (const b of source) {
          size += b.length
          assert(size <= file.bytes)
          h.update(b)
          yield b
        }
      }, createWriteStream(part, { flags:'wx', mode:0o600 }))
      assert(size === file.bytes && h.digest('hex') === file.sha256 && fresh())
      await rename(part, dest)
      console.log('Verified file:', dest)
    } catch (e) {
      await rm(dir, { recursive:true, force:true })
      throw e
    }
  }
  if (pointer) console.log('Verified sequence:', d.sequence)
}
run().catch(e => { console.error('Update stopped:', e.message); process.exitCode = 1 })
```

</details>

### 5.2 用 DN7-Distribution CLI 离线复核

从可信来源取得 [v0.1.4 可执行程序](https://github.com/Digital-Network-7/DN7-Distribution/releases/tag/v0.1.4)。将第一节公钥集保存为 `keys.json`。命令格式如下。

```text
dn7-distribution verify --public-key keys.json mirror <project> <latest|preview|version> --platform <os|-> <arch|-> [--min-sequence N]
```

`--platform` 要求两个位置，未指定的维度写 `-`，不能同时为 `-`。HTTP 请求中直接省略该参数。按下表保存筛选正文，另将其同参数签名保存在正文文件名后追加 `.sig` 的位置。原始响应须逐字节保存，包括换行。

| 公开请求（省略站点和项目） | 本地正文路径 |
|---|---|
| `latest.json?os=linux&arch=x86_64` | `mirror/<project>/latest.linux.x86_64.json` |
| `preview.json?os=linux` | `mirror/<project>/preview.linux.-.json` |
| `latest.json?arch=x86_64` | `mirror/<project>/latest.-.x86_64.json` |
| `<version>/manifest.json?os=linux&arch=x86_64` | `mirror/<project>/manifest@<version>.linux.x86_64.json` |

**每种模式都需要完整原版清单和签名**。在 `mirror/<project>/<version>/` 保存无参数的 `manifest.json`、`manifest.json.sig`，并按相对路径放入**所有匹配文件**。无需下载其余文件。假设 `latest` 选中 `v1.2.3`，下面同时准备双维指针和同版本的固定筛选。

```text
keys.json
mirror/my-app/
├── latest.linux.x86_64.json
├── latest.linux.x86_64.json.sig
├── manifest@v1.2.3.linux.x86_64.json
├── manifest@v1.2.3.linux.x86_64.json.sig
└── v1.2.3/
    ├── manifest.json
    ├── manifest.json.sig
    └── my-app-v1.2.3-linux-x86_64
```

```sh
# 验证平台指针
dn7-distribution verify --public-key keys.json mirror my-app latest \
  --platform linux x86_64 --min-sequence 0

# 验证固定版本，不传 --min-sequence
dn7-distribution verify --public-key keys.json mirror my-app v1.2.3 \
  --platform linux x86_64
```

检查退出码。指针成功时记录 `sequence`，后续将 `--min-sequence` 的值替换为对应的已验证最高序号。固定版本不适用 `--min-sequence`。离线校验不会自动比较本地安装版本。

<a id="tests"></a>

## 六、验收和排错

### 接入项目应补的测试

- [ ] 发布正式版和预览版，核实通道、原始标签及平台映射。测试缺少一个预期附件、摘要错误和草稿，确认在上传前失败。
- [ ] 同一标签、同一 Key、同一批次参数和原件重复同步，不产生重复版本。查验下载文件与 GitHub Release 原件逐字节一致。
- [ ] 至少覆盖一个 Windows 目标和一个 Linux 目标，或项目实际支持的全部目标。测试缺少最新平台包时的回退、锁定目标不兼容的 `404`、多包选择和不支持的平台。
- [ ] 三个入口各测无参数、仅系统、仅架构和双维查询，核对两种签名地址。单维结果应包括另一维为空的匹配文件。固定版本覆盖 `none`、缺包不回退及发布时间核对。
- [ ] 缺少完整清单、摘要不符、筛选结果漏项、重复或文件平台标注错误时均拒绝。离线测试覆盖 `-` 占位、双 `-` 拒绝和固定版本不传序号。
- [ ] 验证 `v1.10.0 > v1.9.0`、相同版本无更新、较旧版本不降级、预览通道可收到正式版。
- [ ] 修改本地测试夹具里的签名、清单或文件任意一字节，模拟过期、序号回退、错误项目或平台、截断下载。每种情况都应停止安装，保留现有程序和已验证序号。
- [ ] 把最终文件名映射、接入配置、检查命令和回退方式写入目标仓库 README。报告哪些步骤使用模拟数据、临时站或真实 Release，避免把本地通过写成生产发布成功。

### 常见故障

| 现象 | 优先处理 |
|---|---|
| Release 已发布，但同步任务没运行 | 检查 `GITHUB_TOKEN` 的触发限制、`needs` 任务名与标签来源。可使用手动补传入口 |
| `Invalid platforms path` | `platforms` 使用去掉公共根目录后的相对路径，检查大小写、扩展名及嵌套目录 |
| 发布返回 `401/403` 或项目不匹配 | 检查仓库 Secret 名、Key 所属项目、启用状态和 `upload/publish` 权限。不要在日志中输出密钥 |
| 发布返回 `409` | 先查版本是否已发布。同一 Key 可续传一致的待发布批次。仅当确认旧任务结束且需要替换自己未发布的批次时，才用 `replace-pending: 'true'`。已发布版本不可覆盖或补文件，改用新版本号 |
| 发布后验签失败 | 先看后台是否已经发布、固定公钥是否正确。不要为重试下架已发布版本。如需改分类，使用后台或另授 `classify` 权限的接口 |
| 查询返回 `422` | 可传 `os`、`arch` 中的一项或两项，使用规范小写值，每项最多一次。检查空值和多余参数。指针名由请求路径决定 |
| 查询返回 `404` 或下载返回 `410` | `404` 表示当前没有可提供的匹配记录，也可能是项目停用、锁定、过期或等待补签。`410` 表示版本已下架。保留当前安装，稍后重新查询 |
| `429`、超时或 `5xx` | 遵循 `Retry-After`，有限退避重试。校验失败或下载不完整时不得安装 |

相关实现见 [v0.1.4 API](https://github.com/Digital-Network-7/DN7-Distribution/blob/v0.1.4/API.md) · [固定版本的发布 Action](https://github.com/Digital-Network-7/DN7-Distribution/blob/9cc75a677e895c171c11aa3eb971dd4bc5420722/action/publish.cjs) · [平台离线校验实现](https://github.com/Digital-Network-7/DN7-Distribution/blob/v0.1.4/src/verify_platform.rs)
