# DN7 Distribution

A self-contained software download site with an embedded admin console, project-scoped API keys, atomic releases and anonymous downloads. One Rust binary serves the UI and the API. SQLite stores the catalog. Local files hold artifact bytes.

[中文使用说明](README.zh-CN.md) · [API](API.md) · [Deployment and operations](deploy/README.md) · [Architecture](ARCHITECTURE.md)

## Run on Linux

Download the matching executable from [Releases](https://github.com/Digital-Network-7/DN7-Distribution/releases) into a dedicated writable directory. Choose `x86_64` or `aarch64` (ARM64) using `uname -m`. For example, on x86_64 run

```sh
chmod +x ./dn7-distribution-v0.1.2-linux-x86_64
./dn7-distribution-v0.1.2-linux-x86_64
```

On first launch, set the password for `admin`. The server starts automatically on `127.0.0.1:8080`. Subsequent launches reuse `config.toml` and `data/` beside the executable, even when started from another directory. Edit `server.listen` in that file to change the port.

## Build from source or use an explicit configuration

Skip `init` for an existing site. When upgrading from v0.1.1 or earlier, read the [project schema change](deploy/README.md#项目字段变更) before starting the new binary.

Use Rust 1.96 or newer, a C/C++ toolchain and CMake to build from source. Start with an empty data directory. Initialization creates a SQLite database with schema v1 and generates a site signing key. The default data directory is `data/` beside the configuration file.

```sh
cargo build --release --locked
export BIN="$PWD/target/release/dn7-distribution"
cp -n config.example.toml config.toml
"$BIN" check --config config.toml
"$BIN" init --config config.toml
"$BIN" serve --config config.toml
```

Initialize once with a 12–256 byte password entered at the prompt or via standard input. The initial username is `admin` unless you append `--username <name>` to the init command. Sign in with both the username and password. Change either under 设置 → 账号与密码 using your current password. Saving signs out every session.

Open [the admin console](http://127.0.0.1:8080/admin/), create a project such as `xxx` and upload files under `v1.0.0`. Visit [the public directory](http://127.0.0.1:8080/) to download them. Visitors share one URL across 21 locales with an English fallback. Downloads support HEAD, single byte ranges, SHA-256 and configurable bandwidth and concurrency limits. Default download limits are 100 Mbps site-wide, 30 Mbps shared by each IP and 24 Mbps per connection. Set the limit to 0 for unlimited bandwidth.

The console is in Chinese. Use 项目 for projects, 手动发布 to publish manually, 管理 Key for project keys and 设置 for settings. Manual hashing requires HTTPS or loopback and supports up to 512 MiB per file. The streaming API supports up to 64 GiB per file. Disabled projects hide existing downloads. Removing a release reserves its version for the life of the project. Projects require a directory path and a description. To permanently delete a project, choose 编辑项目 → 删除项目, type the directory path and confirm. Keys, versions, files and project statistics are removed. The path can be reused. Site totals and audit history are retained.

## Automate publication

Create a project key with upload and publish permissions. Save the one-time value in the build repository as an Actions secret named `DN7_DISTRIBUTION_KEY`. Aggregate artifacts under `dist/` and add a single publish step after building a tag. Replace the example origin. The `@main` example requires the Action to be present on that branch. Pin a reviewed commit SHA for production.

```yaml
- uses: Digital-Network-7/DN7-Distribution@main
  id: release
  with:
    server: https://downloads.example.org
    api-key: ${{ secrets.DN7_DISTRIBUTION_KEY }}
    version: ${{ github.ref_name }}
    files: dist/**
```

Projects have stable, preview and unclassified releases. The optional Action input `channel` overrides automatic classification. The Action verifies the signed manifest against local build hashes and accepts a pinned Ed25519 `public-key`. For mirror verification, pass the entire trusted key set from `/.well-known/dn7-distribution.json` to `verify --public-key`. Obtain the key set through a trusted channel. See [signed metadata](API.md) and [operations](deploy/README.md).

To promote an existing preview without rebuilding, issue a project key with 修改版本分类 (`classify`) and send `{"channel":"stable"}` to `PUT /api/v1/versions/{version}/channel`. The permission is off by default. See the [API example](API.md#修改已发布版本的分类).

See the [sample tag workflow](deploy/example-workflow.yml). The Node 24 Action streams files to HTTPS, strips the common fixed directory prefix, and outputs `steps.release.outputs.url` only after publication. Retry with the same key, version and content. For non-reproducible builds, set `replace-pending: true` under `with` to discard a changed, unpublished batch owned by this key and retry once. Serialize jobs for each version. After key rotation, an administrator can use 项目 → 版本记录 → 丢弃批次 to free an unpublished version. Rotate by issuing a second key, replacing the repository secret and revoking the first key.

## Operations

Use [direct TLS](deploy/https.toml) or a [trusted reverse proxy](deploy/proxy.toml) for remote management. The HTTP development listener allows local administration only. Probe `/healthz` through the configured listener. Keep the entire data directory on one disk, including SQLite and its WAL, the artifacts and `signing.key`. Take a disk snapshot before every upgrade. Snapshots contain the private key. Encrypt them and restrict access as you would for the key itself. The online command `cleanup --config config.toml` permanently reclaims removed artifacts and expired incomplete batches.

Site and project statistics share one start time. Salted IP digests expire after 90 days without a complete download. A later download from that IP then counts as a new unique IP.

See the [test commands](README.zh-CN.md#验收) and [CI](.github/workflows/ci.yml) for the release build, browser, resilience, Action and container checks.
