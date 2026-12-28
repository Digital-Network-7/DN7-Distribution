# Release Channel API Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Let a project key reclassify an existing version without uploading or publishing it again.

**Architecture:** Route the key request by version and the existing admin request by release ID. Check grants and apply both changes in the same shared transaction, then refresh the public snapshot.

**Tech Stack:** Rust, Axum, rusqlite, embedded JavaScript, Python and Playwright.

**Spec:** [Project key access to release channels](../specs/2026-12-28-release-channel-api-design.md)

## Global Constraints

Keep schema v1, existing release artifacts, timestamps, pointer rules, Key defaults and Action behavior. Test on disposable sites only.

## Review Focus

- Other projects can have the same version string.
- Existing publisher keys lack the new permission.
- A pending or removed release must stay in its original state.
- Repeating a successful request must preserve sequences and audit counts.
- Signing failure must leave both SQLite and the public view unchanged.

### Task 1 — Authorize and apply classification

- [x] Extend `tests/versions.py` with a project-specific `classify` key. Verify defaults get 403, invalid Key 401, unknown version 404, pending/removed 409, invalid classification 422. Assert `changed is False` on a retry and unchanged files, time, logs and pointer sequence. Check both same-version isolation and manual pins.
- [x] Extend `tests/signing.py` to verify rollback without a signing key, then verify a promoted release with the existing mirror verifier. Run both scripts against the previous build and confirm failure.
- [x] In `src/admin.rs` allow `classify`. Register `PUT /api/v1/versions/{version}/channel` in `src/app.rs`. In `src/versions.rs` use `Actor::grant`, exact project and version lookup, shared classification and `refresh_release`. Return `ok`, `version`, `channel`, `changed`, `latest`, `preview` with nullable targets. Record the actual actor.
- [x] Run `cargo build --locked` and both Python scripts with `BIN` pointing at the rebuilt binary. Expect both to pass.

### Task 2 — Expose the permission

- [x] In `scripts/test-admin.cjs` check the new permission starts unchecked and appears on a Key issued with it. Run `node scripts/test-directory.cjs "$BIN"` and verify the checkbox is missing.
- [x] Add `classify` as “修改版本分类” in `web/admin/admin.js`. Update `API.md`, `ARCHITECTURE.md` and both READMEs with permission and usage.
- [x] Rebuild and run the browser suite. Run fmt, clippy with warnings denied, cargo test and relevant Python regressions. Check git diff and commit with an English Conventional Commit message.
