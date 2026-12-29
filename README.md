# DN7 Distribution

A self-contained software download site with an embedded admin console, project-scoped API keys, atomic releases and anonymous downloads. One Rust binary serves the UI and the API. SQLite stores the catalog. Local files hold artifact bytes.

[中文使用说明](README.zh-CN.md) · [API](API.md) · [Integration guide for Codex (中文)](docs/DN7-Distribution-Integration.md) · [Deployment and operations](deploy/README.md) · [Architecture](ARCHITECTURE.md)

## Run on Linux

Download the matching executable from [Releases](https://github.com/Digital-Network-7/DN7-Distribution/releases) into a dedicated writable directory. Choose `x86_64` or `aarch64` (ARM64) using `uname -m`. File signatures require v0.1.5 or later and database schema v4.

```sh
chmod +x ./dn7-distribution-v0.1.10-linux-x86_64
./dn7-distribution-v0.1.10-linux-x86_64
```

On first launch, set the password for `admin`. The server starts automatically on `127.0.0.1:8080`. Subsequent launches reuse `config.toml` and `data/` beside the executable, even when started from another directory. Edit `server.listen` in that file to change the port.

If the program panics, copy the single `dn7-panic` line from stderr or the container logs. [Report a bug](https://github.com/Digital-Network-7/DN7-Distribution/issues/new?template=bug_report.yml) with steps to reproduce it. Remove secrets and personal data before posting.

## Build from source or use an explicit configuration

**Before upgrading an existing site**, stop the service and [back up the entire data directory](deploy/README.md#磁盘快照和在线清理). For v0.1.1 and earlier, first follow the [project schema instructions](deploy/README.md#项目字段变更). For schema v1, v2 or v3, [restore and test a backup](deploy/README.md#平台元数据升级) first. With the service stopped, use the new binary to run `migrate --config /path/to/config.toml` on the restored copy. Verify the files and signatures before switching to the upgraded data directory. Skip `init` on existing sites.

Use Rust 1.96 or newer, a C/C++ toolchain and CMake to build from source. Start with an empty data directory. Initialization creates a SQLite database with schema v4 and generates a site signing key. The default data directory is `data/` beside the configuration file.

```sh
cargo build --release --locked
export BIN="$PWD/target/release/dn7-distribution"
cp -n config.example.toml config.toml
"$BIN" check --config config.toml
"$BIN" init --config config.toml
"$BIN" serve --config config.toml
```

Initialize once with a 12–256 byte password entered at the prompt or via standard input. The initial username is `admin` unless you append `--username <name>` to the init command. Sign in with both the username and password. Change either under 设置 → 账号与密码 using your current password. Saving signs out every session.

Open [the admin console](http://127.0.0.1:8080/admin/), create a project such as `xxx` and upload files under `v1.0.0`. Visit [the public directory](http://127.0.0.1:8080/) to download them. Visitors share one URL across 21 locales with an English fallback. Downloads support HEAD, single byte ranges, SHA-256 and configurable bandwidth and concurrency limits. By default, the site allows unlimited concurrent downloads (0) and up to 12 per IP. Bandwidth defaults to 100 Mbps site-wide, 30 Mbps per IP and 24 Mbps per connection. Set a bandwidth limit to 0 to disable it.

The console is in Chinese. Use 项目 for projects, 手动发布 to publish manually, 管理 Key for project keys and 设置 for settings. Manual hashing requires HTTPS or loopback and supports up to 512 MiB per file. The streaming API supports up to 64 GiB per file. Disabled projects hide existing downloads. Removing a release reserves its version for the life of the project. Projects require a directory path and a description. To permanently delete a project, choose 编辑项目 → 删除项目, type the directory path and confirm. Keys, versions, files and project statistics are removed. The path can be reused. Site totals and audit history are retained.

## Automate publication

Create a project key with upload and publish permissions. Save the one-time value in the build repository as an Actions secret named `DN7_DISTRIBUTION_KEY`. Aggregate artifacts under `dist/` and add a single publish step after building a tag. This example publishes a stable build containing `dist/linux/app` for Linux ARM64. Replace the example origin, channel and file mapping to match your build. This example pins the file-signing Action used by v0.1.5. Review future updates before changing the commit SHA.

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

Set `channel` (`stable`, `preview` or `none`) and both [platform fields](API.md#文件平台) explicitly for predictable updates. `platforms` maps release-relative paths to JSON objects. The server infers a missing channel from the version and a missing `os` or `arch` from the filename alone. Use `null` to clear either field. Administrators can edit the platform after publication under 项目 → 版本记录.

The Action fetches one public `manifest.json` after publication, compares URLs, sizes, digests and platforms with the release batch, and verifies each file signature. Pin an independently trusted Ed25519 `public-key` (64 lowercase hex digits). Without a pin, the Action trusts the key returned by the publishing API.

Upgrade the server first, then pin the Action to a reviewed commit supporting file signatures. An older Action expects detached signatures. If a new Action ran against the old server, rerun the job with the original artifacts after migration. The release may already exist.

To promote an existing preview without rebuilding, issue a project key with 修改版本分类 (`classify`) and send `{"channel":"stable"}` to `PUT /api/v1/versions/{version}/channel`. The permission is off by default. See the [API example](API.md#修改已发布版本的分类).

See the [sample tag workflow](deploy/example-workflow.yml). The Node 24 Action streams files to HTTPS, strips the common fixed directory prefix, and outputs `steps.release.outputs.url` only after publication. Retry with the same key, version, content and platform settings. For non-reproducible builds, set `replace-pending: true` under `with` to discard a changed, unpublished batch owned by this key and retry once. Serialize jobs for each version. After key rotation, an administrator can use 项目 → 版本记录 → 丢弃批次 to free an unpublished version. Rotate by issuing a second key, replacing the repository secret and revoking the first key.

## Find and verify a platform update

Fetch `GET /xxx/latest.json?os=linux&arch=aarch64` over HTTPS without a project key. All three endpoints return `version` and `files`. Each file has a root-relative `url`, `bytes`, `sha256` and a Base64 `signature`. Only unspecified platform fields appear in each result. Omit both selectors to get all files in the selected release. Resolve URLs against the trusted origin.

- The filtered `latest.json` selects the highest compatible stable release by SemVer. `/xxx/preview.json?os=linux` also considers preview releases and matches any Linux architecture. A manual lock limits selection to the effective pointer target.
- `/xxx/v1.0.0/manifest.json?arch=aarch64` selects ARM64 files only from `v1.0.0`, even for `channel=none`. No match returns 404.

Pass `installed_sha256` as 64 lowercase hex digits for the original installed artifact. If exactly one file matches the selection and has this digest, the server returns 204 with no body. Multiple matches or a different digest return 200. A 200 response alone does not imply a newer version. Check the returned version before upgrading.

Obtain the key set from `/.well-known/dn7-distribution.json` through a trusted channel and save it as `keys.json`. Follow the [mirror layout](API.md#校验平台更新) to save the single 200 JSON response and all files it lists. Run the command for your query.

```sh
dn7-distribution verify --public-key keys.json mirror xxx latest --platform linux aarch64
dn7-distribution verify --public-key keys.json mirror xxx preview --platform linux -
dn7-distribution verify --public-key keys.json mirror xxx v1.0.0 --platform - aarch64
```

Use `-` for one omitted field in the CLI and mirror filenames. Each Ed25519 signature covers the 32 raw bytes of the file’s SHA-256 digest. Metadata such as version, platform, URL and update selection relies on HTTPS. A valid file signature alone cannot establish freshness or prevent rollback. The CLI no longer accepts `--min-sequence`.

## Operations

Use [direct TLS](deploy/https.toml) or a [trusted reverse proxy](deploy/proxy.toml) for remote management. The HTTP development listener allows local administration only. Probe `/healthz` through the configured listener. Keep the entire data directory on one disk, including SQLite and its WAL, the artifacts and `signing.key`. Take a disk snapshot before every upgrade. Snapshots contain the private key. Encrypt them and restrict access as you would for the key itself. The online command `cleanup --config config.toml` permanently reclaims removed artifacts and expired incomplete batches.

Site and project statistics share one start time. Salted IP digests expire after 90 days without a complete download. A later download from that IP then counts as a new unique IP.

See the [test commands](README.zh-CN.md#验收) and [CI](.github/workflows/ci.yml) for the release build, browser, resilience, Action and container checks.
