<p align="center">
  <img src="assets/crocode-logo.svg" alt="CroCode logo" width="200">
</p>

<h1 align="center">CroCode</h1>

<p align="center">
  <strong>Self-hostable AI code review for GitHub.</strong>
  <br>
  <strong>Use your Claude Code or Codex subscription. No API key needed.</strong>
  <br>
   <em>CroCode runs Claude Code,
  Codex, or OpenCode in a read-only container, checks every finding against
  the diff, and posts inline review comments with severity and suggested
  fixes.</em>
</p>

<p align="center">
  <a href="https://www.rust-lang.org/"><img alt="Rust 1.89 or newer" src="https://shieldcn.dev/badge/Rust-1.89%2B-dea584.svg?variant=branded&amp;logo=rust"></a>
  <a href="https://nextjs.org/"><img alt="Next.js 16" src="https://shieldcn.dev/badge/Next.js-16-000000.svg?variant=branded&amp;logo=nextdotjs"></a>
  <a href="docker-compose.yml"><img alt="Docker Compose" src="https://shieldcn.dev/badge/Docker_Compose.svg?variant=branded&amp;logo=docker&amp;color=1D63ED"></a>
  <a href="https://github.com/kacigaya/crocode/blob/main/LICENSE"><img alt="Apache 2.0 License" src="https://shieldcn.dev/github/license/kacigaya/crocode.svg?variant=branded&amp;color=ffffff&amp;logoColor=18181b"></a>
</p>

<p align="center">
  <a href="#quick-start"><img alt="Quick start" src="https://shieldcn.dev/badge/Quick_start.svg?variant=secondary&amp;logo=ri:RiRocketLine"></a>
  <a href="https://kacigaya.github.io/crocode/docs/"><img alt="Documentation" src="https://shieldcn.dev/badge/Documentation.svg?variant=secondary&amp;logo=ri:RiBookOpenLine"></a>
  <a href="https://github.com/kacigaya/crocode/releases"><img alt="Releases" src="https://shieldcn.dev/badge/Releases.svg?variant=secondary&amp;logo=ri:RiPriceTag3Line"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/review-dark.png">
    <img alt="CroCode dashboard showing sample findings grouped by severity" src="assets/screenshots/review-light.png" width="100%">
  </picture>
</p>

## Quick start

Use a dedicated Linux host (AMD64 or ARM64) with Docker Compose and a public
HTTPS address. The worker needs access to the Docker socket. Agent containers
allow outbound traffic by default. Read the [security model](docs/security.md)
before reviewing untrusted code.

```bash
git clone https://github.com/kacigaya/crocode.git
cd crocode
cp .env.example .env && chmod 600 .env
```

1. Set these values in `.env`. Leave the GitHub App fields empty for dashboard setup.

   - Use different URL-safe passwords for `POSTGRES_PASSWORD` and `CROCODE_DB_PASSWORD`.
     Match them in `MIGRATION_DATABASE_URL` and `DATABASE_URL`, respectively.
   - Set `DOCKER_GID` to the output of `stat -c '%g' /var/run/docker.sock`.
   - Set `CROCODE_DEFAULT_AGENT` and its [credentials](#agents).

2. Create the work directory, build the sandbox, and start the services.
   The host and worker must use the same absolute path for `CROCODE_WORK_DIR`.

   ```bash
   sudo install -d -m 0755 -o 10000 -g 10000 /var/lib/crocode/work
   sudo docker build -t crocode-sandbox:latest docker/sandbox
   sudo docker compose --profile dashboard up -d --build
   ```

3. Configure your HTTPS reverse proxy to send `/webhooks/github` to the API
   on port 8080 and all other requests to the dashboard on port 3000.

4. Get the private setup link from the dashboard logs.

   ```bash
   sudo docker compose logs web | grep setup
   ```

5. Open the link using your public address. Confirm the address and app name,
   select **Create the GitHub App**, then confirm on GitHub. Install the app
   on your repositories and sign in to the dashboard.

For guided setup in Claude Code or Codex, use the [crocode-setup skill](.agents/skills/crocode-setup/SKILL.md).
For an existing app, follow [manual GitHub App setup](docs/github-app.md).
Environment variables override stored app credentials.

## Agents

| Agent | Subscription | API key |
| --- | --- | --- |
| `claude` | Run `claude setup-token` and set `CLAUDE_CODE_OAUTH_TOKEN` | `ANTHROPIC_API_KEY` |
| `codex` | Set `CROCODE_CODEX_AUTH_DIR` to a [dedicated ChatGPT login directory](docs/configuration.md#codex-with-a-chatgpt-subscription) | `CODEX_API_KEY` |
| `opencode` | — | [Provider key](docs/configuration.md#provider-credentials), such as `OPENROUTER_API_KEY` |

[Subscription reviews](docs/configuration.md#use-a-subscription) count toward your plan limits.
The example enables Claude Code and OpenCode. Before adding Codex to `CROCODE_AGENTS`,
[verify that Docker allows bubblewrap namespaces](docker/README.md#local-verification).

## How reviews work

1. CroCode verifies the GitHub webhook signature and queues the review in Postgres.
   A new push cancels the previous review.
2. The worker reads `.crocode.yml` from the base commit and scans changed files
   with OpenGrep offline. The agent receives scan results and GitHub CI status as hints.
3. The agent reviews a read-only checkout without a GitHub token. CroCode never
   runs pull request code or tests.
4. CroCode keeps only findings on the diff, redacts secrets, and posts a summary
   with inline comments for new findings. It never approves a pull request or
   requests changes. Confidence scores are the agent's estimates.

To [review a draft or rerun a review](docs/configuration.md#request-a-review),
mention `@<slug>` in a pull request comment or select **Request review** in the dashboard.
Use your GitHub App's slug.

To [commit a suggested fix](docs/configuration.md#apply-a-suggestion), reply
`@<slug> apply` to the inline comment. If the comment has no code, CroCode
generates a fix first. Check it, then reply again to commit it.

## Repository config

Add `.crocode.yml` to the default branch. [All fields](docs/configuration.md#repository-config) are optional.

```yaml
agent: claude
min_severity: low
max_comments: 20
review_drafts: false
ignore:
  - "docs/**"
instructions: |
  Focus on authentication and data loss.
```

## Development

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:55432/postgres \
  cargo test --all -- --include-ignored
```

```bash
cd web
bun install --frozen-lockfile
bun run lint
bun run typecheck
bun test
bun run build
```

[Dashboard](docs/dashboard.md) · [REST API](docs/api.md) · [Docker images](docker/README.md) · [Review evaluation](docs/evaluation.md)

## Support

For help with CroCode, email [contact@gaya.anonaddy.com](mailto:contact@gaya.anonaddy.com).
To report a bug or request a feature, [open an issue](https://github.com/kacigaya/crocode/issues).
Issues are public. Remove tokens, private keys, and private code from logs before you send them.

## License

[Apache License 2.0](LICENSE)
