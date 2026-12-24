# Container images

Both Dockerfiles use base images and npm packages that support Linux ARM64 and AMD64.
Build on a native runner for each architecture, or use a configured buildx builder.
No image contains credentials.

## Build

1. Build the API and worker image from the repository root.

   ```sh
   sudo docker build -t crocode:latest .
   ```

2. Build the sandbox image on the same Docker daemon that the worker will use.

   ```sh
   sudo docker build -t crocode-sandbox:latest docker/sandbox
   ```

3. Check the installed versions without network access.

   ```sh
   sudo docker run --rm --network none crocode:latest --help
   sudo docker run --rm --network none crocode-sandbox:latest claude --version
   sudo docker run --rm --network none crocode-sandbox:latest codex --version
   sudo docker run --rm --network none crocode-sandbox:latest opencode --version
   ```

The sandbox uses Node 24 LTS on Debian Bookworm.
It removes npm and Corepack after installation. Review jobs do not need package managers.
Its build arguments pin the agent packages:

| Build argument | Default | npm package |
| --- | --- | --- |
| `CLAUDE_CODE_VERSION` | `2.1.316` | `@anthropic-ai/claude-code` |
| `CODEX_VERSION` | `0.166.0` | `@openai/codex` |
| `OPENCODE_VERSION` | `1.19.5` | `opencode-ai` |

The package names match the official [Claude Code install guide](https://code.claude.com/docs/en/setup#install-with-npm), [Codex install guide](https://learn.chatgpt.com/docs/codex/cli#npm), and [OpenCode install guide](https://opencode.ai/docs/#install).
OpenCode stays on version 1. Version 2 is a separate upgrade.
Recheck the CLI flags and security probes when you change these pins.

## CI image builds

`.github/workflows/ci.yml` builds the images on native AMD64 and ARM64 runners. It does not push them.
The `changes` job selects the images to build:

- Server image: `Dockerfile`, `.dockerignore`, `Cargo.toml`, `Cargo.lock`, `crates/`, or `migrations/` changed.
- Sandbox image: `docker/sandbox/` changed.
- Both images: `.github/workflows/ci.yml` changed, or CI cannot find the changed files.

If you add a build input outside these paths, add it to the `changes` job.

A pull request compares with its base. A push to `main` compares with the last commit that passed CI there, so a failed build is not skipped later.

Each image and platform has its own GitHub Actions layer cache. Only runs on `main` write it.
The server image compiles the Rust dependencies in their own layer. A Rust change or a new release version compiles only the CroCode crates.
A dependency change compiles everything. If you add a crate, copy its `Cargo.toml` in the `manifests` stage of `Dockerfile`.
A new commit on a pull request cancels the older CI run.
Runs on `main` always finish, because a release needs the checks of its commit.

## Static analysis tools

The sandbox image includes these pinned tools for the [static analysis](../docs/configuration.md#static-analysis) step:

| Tool | Version | License |
| --- | --- | --- |
| [OpenGrep](https://github.com/opengrep/opengrep) | 1.33.1, `manylinux` binary | LGPL-2.1 |
| [opengrep-rules](https://github.com/opengrep/opengrep-rules) | commit `f1d2b562` | LGPL-2.1 with the Commons Clause |

The build checks the SHA-256 of each download. It keeps only rule files from the language directories.
It drops test fixtures, autofix samples, and tooling. The rules are in `/opt/opengrep-rules`.

OpenGrep is a Nuitka onefile binary. It unpacks itself on first run. The build unpacks it into
`/opt/opengrep-cache`, so a scan needs no writable, executable directory. The worker sets
`XDG_CACHE_HOME` to that path for scan jobs only.

To update a pin:

1. Change `OPENGREP_VERSION` or `OPENGREP_RULES_COMMIT` in `docker/sandbox/Dockerfile`.
2. Replace the matching SHA-256 values. Check them against the GitHub release asset digests.
3. Rebuild the image and scan a small fixture.

### opengrep-rules license

The rules use LGPL-2.1 with the [Commons Clause](https://commonsclause.com/) condition.
The condition does not grant the right to sell a product or service whose value derives
entirely or substantially from the rules. This includes paid hosting or support for such a product.
CroCode code stays Apache-2.0. The condition applies to the bundled rules, and so to sandbox images that contain them.
If you offer CroCode as a paid service, check this condition first. You can remove the rules
from the image and set `CROCODE_SAST=off`, or mount another rule set and set `CROCODE_SAST_RULES`.

## Worker access

The server image runs as uid/gid `10000:10000`.
The worker needs write access to `CROCODE_WORK_DIR` and access to the Docker socket.
Give the worker the socket's host group ID as a supplementary group.
The API does not need the socket.

Socket access is a host trust boundary.
A process with this access can ask Docker to mount host files or start privileged containers.
A non-root worker with socket access still has effective control of the Docker host.
Use a dedicated host or daemon for untrusted reviews.

The worker starts sibling containers through the host daemon.
The work directory must exist at the same absolute path on the host and in the worker.
The sandbox must never receive the socket, GitHub token, or GitHub App private key.

## Local verification

ARM64 checks on 2026-11-01 used no agent credentials and no paid model calls.
All three CLIs reported the pinned versions as uid/gid `10001:10001`.
The probe used the flags from `crates/server/src/sandbox.rs`, including the read-only root, no capabilities, no privilege escalation, and resource limits.
Writes to `/repo`, `/input`, and `/etc` failed.
Writes to `/output`, `/tmp`, and `/home/agent` worked.

Claude accepted CroCode's complete flag set.
It returned `Not logged in` with zero API usage.
Codex accepted `exec --sandbox read-only` and reached HTTP 401 without a token.
These checks do not prove a complete model review or GitHub publication.

A separate `codex sandbox -- sh -c 'cat /repo/hello.txt'` probe failed:

```text
bwrap: No permissions to create a new namespace
```

Docker's default namespace restrictions block bubblewrap on this host.
The deprecated `features.use_legacy_landlock=true` option also failed.
It reported that restricted execution requires bubblewrap to isolate app-server sockets.
Adding that option does not fix this version.

The sandbox image supplies Bubblewrap 0.12.0 on `PATH`, which Codex prefers
over its bundled copy. Its source archive is pinned by SHA-256. A one-line
compatibility patch uses `NLM_F_REPLACE` instead of `NLM_F_EXCL` when assigning
the loopback address. gVisor already assigns that address in a new network
namespace. Other netlink errors remain fatal. This does not skip namespace
creation or disable the Codex sandbox.

The patch follows the [upstream discussion](https://github.com/containers/bubblewrap/issues/745).
Remove it when a released Bubblewrap or gVisor handles this case without it.

ARM64 checks on 2026-11-02 passed with `runsc` 20261026.0 and the patched image:

1. Codex sandbox startup succeeded as uid/gid `10001:10001` with all capabilities dropped and no privilege escalation.
2. Repository reads succeeded. Writes to the repository, `/etc`, and a separate writable outer mount failed.
3. A direct TCP connection worked outside the Codex sandbox. The same connection failed with `EPERM` inside it.

Repeat the checks on the Docker host with
`sudo bash docker/sandbox/tests/check-codex.sh`. The test makes a plain TCP
connection to `1.1.1.1:443` outside the inner sandbox, then checks that Codex
blocks it. It sends no application data. It needs Internet access.
The Bubblewrap build runs its upstream test suite; namespace integration tests
skip in the Docker build stage. The runtime checks cover those boundaries.

Use `CROCODE_SANDBOX_RUNTIME=runsc` for this configuration. Docker's default
runtime stays `runc`. Re-run these probes before changing Codex, Bubblewrap,
or gVisor versions. Do not use privileged containers or a sandbox bypass.

An OpenCode project-plugin probe executed code with the old command before model access.
CroCode now uses `--pure` and disables project config, Claude config, and external skill discovery.
The same plugin probe did not execute with those controls.

Local AMD64 builds were not possible because this ARM64 host has no AMD64 emulator.
[CI passed both image builds](https://github.com/kacigaya/crocode/actions/runs/41360371611) on native AMD64 and ARM64 runners without pushing images.

## Database role checks

The Postgres bootstrap script creates a separate runtime login.
The `migrate` service applies schema changes before runtime services start.
Existing volumes need the [database upgrade steps](../docs/configuration.md#database-setup-and-upgrades).
Do not remove a database volume to apply these changes.

After migration, run the permission test against a disposable Postgres container:

```sh
sudo docker exec -i YOUR_TEST_POSTGRES_CONTAINER \
  psql -U YOUR_TEST_DATABASE_OWNER -d YOUR_TEST_DATABASE \
  < docker/postgres/tests/runtime.sql
```

The test checks data access, rejects table creation and table changes, and checks that migration history is inaccessible.
It rolls back its data changes.
