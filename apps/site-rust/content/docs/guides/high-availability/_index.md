+++
title = "How do I run FullRevenue with high availability? | FullRevenue Docs"
description = "Run two or more replicas of the FullRevenue image behind a load balancer on one Postgres with a standby. Migrations and background work run once under Postgres locks."
template = "doc-guides.html"
sort_by = "none"

[extra]
section = "guides"
slug = "high-availability"
path = "/docs/guides/high-availability"
active_nav = "/docs"
og_type = "article"
image = "og.png"
image_width = 1280
image_height = 640
image_alt = "FullRevenue: in-app purchases and subscriptions for every app"
modified = "2026-11-23"
+++


# How do I run FullRevenue with high availability? {#how-do-i-run-fullrevenue-with-high-availability}

Run **two or more replicas** of the same FullRevenue image behind a load balancer, on **one managed Postgres with a standby** (Amazon RDS Multi-AZ, Cloud SQL with high availability, or Aurora). Every replica serves the SDK API, the REST API, store notifications and the dashboard, and they share all state through Postgres, so any replica can answer any request. Losing a replica, a node or a whole availability zone does not stop purchases, and upgrades replace one replica at a time.

The server repository has three reference setups, all checked in CI and none applied for you:

<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Where</th>
<th>Setup</th>
<th>What it creates</th>
</tr>
</thead>
<tbody>
<tr>
<td>Any Kubernetes (EKS, GKE, AKS, on-premises)</td>
<td><a href="https://github.com/fullappio/fullrevenue/tree/main/deploy/helm/revenuedot">Helm chart</a></td>
<td>Deployment with autoscaling, PodDisruptionBudget, Service, Ingress, probes, a migration Job, non-root pods on a read-only filesystem</td>
</tr>
<tr>
<td>AWS</td>
<td><a href="https://github.com/fullappio/fullrevenue/tree/main/deploy/terraform/aws">Terraform: <code>deploy/terraform/aws</code></a></td>
<td>VPC over 3 zones, RDS PostgreSQL Multi-AZ, ECS on Fargate (2 to 10 tasks), Application Load Balancer, ACM certificate, Secrets Manager, KMS, 9 CloudWatch alarms</td>
</tr>
<tr>
<td>Google Cloud</td>
<td><a href="https://github.com/fullappio/fullrevenue/tree/main/deploy/terraform/gcp">Terraform: <code>deploy/terraform/gcp</code></a></td>
<td>Cloud Run (2 to 10 instances), Cloud SQL for PostgreSQL with regional availability and point-in-time recovery, Secret Manager, an uptime check and alert policies</td>
</tr>
</tbody>
</table></div>

All three run the published image, [`ghcr.io/fullappio/fullrevenue`](https://github.com/fullappio/fullrevenue/pkgs/container/fullrevenue), built for amd64 and arm64 on every change and tagged `latest`, by date (`2026.10.03`) and by commit. The chart and the AWS Terraform default to it; pin a date or commit tag in production (`image.tag` in the chart, `image` in Terraform) so every replica runs the same build. Cloud Run pulls from Artifact Registry only: copy the image there (`docker pull ghcr.io/fullappio/fullrevenue:<tag>`, `docker tag`, `docker push`) or make an Artifact Registry remote repository that proxies `ghcr.io`, and set the GCP Terraform's `image` to that path.

## What keeps replicas from stepping on each other<a class="h-anchor" href="#what-keeps-replicas-from-stepping-on-each-other" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#what-keeps-replicas-from-stepping-on-each-other}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Work</th>
<th>How it runs once</th>
</tr>
</thead>
<tbody>
<tr>
<td>Database migrations</td>
<td>A replica that starts takes a Postgres advisory lock before it migrates. The first one migrates; the others wait, then find nothing to do. Or run them once before the rollout (the Helm hook Job, <code>node --import tsx src/migrate.node.ts</code>) and start replicas with <code>FULLREVENUE_MIGRATE=skip</code></td>
</tr>
<tr>
<td>The background job (expirations, Google Play voided purchases, webhooks, integrations, alert emails, win-back emails, credential checks, exports)</td>
<td>Every replica tries every 30 seconds; only the one that gets a Postgres advisory lock runs it, and the others skip that turn. If that replica dies, Postgres drops its lock with its connection and another replica runs the next turn</td>
</tr>
<tr>
<td>Each webhook delivery</td>
<td>Claimed before it is sent, with a 2-minute lease, and only while no other delivery to the same webhook is being sent. Two runs never send the same delivery, and each webhook gets its deliveries one at a time, oldest first. A run claims deliveries for up to 20 seconds and sends to up to 8 webhooks in parallel</td>
</tr>
<tr>
<td>Each expiration</td>
<td>Recorded in one transaction that marks the subscription, so it is recorded once</td>
</tr>
<tr>
<td>Each alert email</td>
<td>Sent only by the run that changed the alert's state</td>
</tr>
<tr>
<td>Sessions, rate limits, FullRevenue AI answers, OAuth codes</td>
<td>Kept in Postgres already</td>
</tr>
</tbody>
</table></div>

Webhooks are delivered **at least once**, as with RevenueCat: a replica killed after your endpoint answered but before the result was saved sends that delivery again 2 minutes later. Deduplicate on `event.id` ([Webhooks](/docs/guides/webhooks)).

## Settings for several replicas<a class="h-anchor" href="#settings-for-several-replicas" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#settings-for-several-replicas}
<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>
<thead>
<tr>
<th>Variable</th>
<th>Default</th>
<th>What it does</th>
</tr>
</thead>
<tbody>
<tr>
<td><code>FULLREVENUE_PUBLIC_URL</code></td>
<td>unset</td>
<td><strong>Required.</strong> The address behind the load balancer, used in emails and dashboard links. Without it, a replica guesses from the last request it saw</td>
</tr>
<tr>
<td><code>FULLREVENUE_MIGRATE</code></td>
<td><code>auto</code></td>
<td><code>auto</code> migrates on start under the lock. <code>skip</code> never migrates (a separate job does) and refuses to start while the database is missing a migration, naming the command to run</td>
</tr>
<tr>
<td><code>FULLREVENUE_BACKGROUND_JOBS</code></td>
<td><code>on</code></td>
<td><code>off</code> keeps a replica to requests only</td>
</tr>
<tr>
<td><code>FULLREVENUE_TICK_INTERVAL_MS</code></td>
<td><code>30000</code></td>
<td>How often each replica tries to run the background job</td>
</tr>
<tr>
<td><code>FULLREVENUE_SHUTDOWN_DELAY_MS</code></td>
<td><code>5000</code></td>
<td>After SIGTERM, how long a replica keeps answering while <code>/readyz</code> says 503, so the load balancer stops sending it requests</td>
</tr>
<tr>
<td><code>FULLREVENUE_SHUTDOWN_TIMEOUT_MS</code></td>
<td><code>20000</code></td>
<td>Longest wait for requests in flight and a running background job before the replica exits</td>
</tr>
<tr>
<td><code>DATABASE_POOL_MAX</code></td>
<td><code>10</code></td>
<td>Postgres connections per replica (at least 2). Replicas times this must stay under the database's <code>max_connections</code></td>
</tr>
<tr>
<td><code>FULLREVENUE_ARCHIVE_DIR</code></td>
<td><code>.data/archives</code></td>
<td>Set <code>db</code> (or an S3 bucket with <code>FULLREVENUE_ARCHIVE_S3_*</code>): a folder on one replica's disk is gone when that replica is replaced. The chart and both Terraform setups set <code>db</code></td>
</tr>
<tr>
<td><code>FULLREVENUE_ENCRYPTION_KEY</code></td>
<td>unset</td>
<td>The same value on every replica, from your secret store. It seals integration and export credentials</td>
</tr>
</tbody>
</table></div>

Everything else is the same as a single server ([Self-hosting](/docs/guides/self-hosting#settings)).

## Health checks and shutdown<a class="h-anchor" href="#health-checks-and-shutdown" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#health-checks-and-shutdown}
- `GET /healthz` is **liveness**: 200 while the process runs. It never asks the database, so a database failover does not restart every replica.
- `GET /readyz` is **readiness**: 200 when the database answers within 2 seconds and the replica is not shutting down, 503 otherwise. Point Kubernetes' readiness probe here. On ECS, where a failed load balancer check also replaces the task, the AWS setup checks `/healthz` instead, so a slow database does not restart every task; ECS takes a task out of the load balancer before it sends SIGTERM.
- On **SIGTERM** (Kubernetes, ECS, `docker stop`), a replica turns `/readyz` to 503, stops its background job, waits `FULLREVENUE_SHUTDOWN_DELAY_MS`, closes its port, finishes requests in flight and any running background job, then exits 0. A background job that is running stops after the webhooks in flight; the rest waits for the next run on another replica. Keep the delay plus the timeout under your platform's grace period (30 seconds on Kubernetes and in the AWS setup; Cloud Run allows 10, so the Google Cloud setup uses 0 and 8).

## Kubernetes with Helm<a class="h-anchor" href="#kubernetes-with-helm" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#kubernetes-with-helm}
Create a Secret with the database URL and one with the server's secrets, then install the chart from a checkout of the server repository:

<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">kubectl</span><span style="color:var(--code-string)"> create</span><span style="color:var(--code-string)"> namespace</span><span style="color:var(--code-string)"> fullrevenue</span></span>&#10;<span class="line"><span style="color:var(--code-function)">kubectl</span><span style="color:var(--code-constant)"> -n</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> create</span><span style="color:var(--code-string)"> secret</span><span style="color:var(--code-string)"> generic</span><span style="color:var(--code-string)"> fullrevenue-db</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --from-literal=DATABASE_URL=</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">postgres://fullrevenue:&#x3C;password>@&#x3C;host>:5432/fullrevenue?sslmode=require</span><span style="color:var(--code-punct)">'</span></span>&#10;<span class="line"><span style="color:var(--code-function)">kubectl</span><span style="color:var(--code-constant)"> -n</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> create</span><span style="color:var(--code-string)"> secret</span><span style="color:var(--code-string)"> generic</span><span style="color:var(--code-string)"> fullrevenue-secrets</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --from-literal=FULLREVENUE_ENCRYPTION_KEY=</span><span style="color:var(--code-punct)">"$(</span><span style="color:var(--code-function)">openssl</span><span style="color:var(--code-string)"> rand </span><span style="color:var(--code-constant)">-base64</span><span style="color:var(--code-constant)"> 32</span><span style="color:var(--code-punct)">)"</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --from-literal=FULLREVENUE_SMTP_URL=</span><span style="color:var(--code-punct)">'</span><span style="color:var(--code-string)">smtps://&#x3C;user>:&#x3C;password>@smtp.example.com:465</span><span style="color:var(--code-punct)">'</span></span>&#10;<span class="line"><span style="color:var(--code-function)">helm</span><span style="color:var(--code-string)"> install</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> deploy/helm/revenuedot</span><span style="color:var(--code-constant)"> -n</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --set</span><span style="color:var(--code-string)"> image.repository=</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-string)">registr</span><span style="color:var(--code-fg)">y</span><span style="color:var(--code-punct)">></span><span style="color:var(--code-string)">/fullrevenue</span><span style="color:var(--code-constant)"> --set</span><span style="color:var(--code-string)"> image.tag=</span><span style="color:var(--code-punct)">&#x3C;</span><span style="color:var(--code-string)">ta</span><span style="color:var(--code-fg)">g</span><span style="color:var(--code-punct)">></span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --set</span><span style="color:var(--code-string)"> publicUrl=https://fullrevenue.example.com</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --set</span><span style="color:var(--code-string)"> database.existingSecret=fullrevenue-db</span><span style="color:var(--code-constant)"> --set</span><span style="color:var(--code-string)"> secrets.existingSecret=fullrevenue-secrets</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --set</span><span style="color:var(--code-string)"> ingress.enabled=</span><span style="color:var(--code-constant)">true</span><span style="color:var(--code-constant)"> --set</span><span style="color:var(--code-string)"> ingress.className=nginx</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --set</span><span style="color:var(--code-string)"> ingress.hosts[0].host=fullrevenue.example.com</span><span style="color:var(--code-constant)"> \</span></span>&#10;<span class="line"><span style="color:var(--code-constant)">  --set</span><span style="color:var(--code-string)"> ingress.hosts[0].paths[0].path=/</span><span style="color:var(--code-constant)"> --set</span><span style="color:var(--code-string)"> ingress.hosts[0].paths[0].pathType=Prefix</span></span>&#10;<span class="line"><span style="color:var(--code-function)">kubectl</span><span style="color:var(--code-constant)"> -n</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-string)"> rollout</span><span style="color:var(--code-string)"> status</span><span style="color:var(--code-string)"> deploy/fullrevenue</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-function)"> helm</span><span style="color:var(--code-string)"> test</span><span style="color:var(--code-string)"> fullrevenue</span><span style="color:var(--code-constant)"> -n</span><span style="color:var(--code-string)"> fullrevenue</span></span></code></pre></div>

What the chart does by default:
- **Two to ten replicas**, scaled on CPU, spread over zones and nodes, with a PodDisruptionBudget that keeps one up during node drains and `maxUnavailable: 0` on rollouts.
- **Migrations** in a `pre-install,pre-upgrade` hook Job when `database.existingSecret` is set (replicas then start with `FULLREVENUE_MIGRATE=skip`); otherwise each replica migrates on start under the lock. Set `migrations.mode` to `job` or `startup` to choose. Helm waits 5 minutes for the Job by default; pass `--timeout 15m` when a migration may take longer.
- **Probes:** startup and liveness on `/healthz`, readiness on `/readyz`.
- **Security:** uid 1000, no privilege escalation, every capability dropped, read-only root filesystem with a small `/tmp`, no service account token. `networkPolicy.enabled=true` admits traffic only on the HTTP port.
- **Archives** in Postgres unless you set `archives.s3.bucket` (with an access key in your Secret; role credentials such as IRSA are not read yet).

For ingress-nginx, add `nginx.ingress.kubernetes.io/proxy-buffering: "off"` so [FullRevenue AI](/docs/guides/fullrevenue-ai) answers stream. For a quick evaluation without a database, `--set postgresql.enabled=true` adds one Postgres pod with a volume: no failover and no backups, so never for real purchases. All values are documented in the chart's [`values.yaml`](https://github.com/fullappio/fullrevenue/blob/main/deploy/helm/revenuedot/values.yaml).

## AWS with Terraform (ECS on Fargate)<a class="h-anchor" href="#aws-with-terraform-ecs-on-fargate" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#aws-with-terraform-ecs-on-fargate}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">cd</span><span style="color:var(--code-string)"> deploy/terraform/aws</span></span>&#10;<span class="line"><span style="color:var(--code-function)">cp</span><span style="color:var(--code-string)"> terraform.tfvars.example</span><span style="color:var(--code-string)"> terraform.tfvars</span><span style="color:var(--code-comment);font-style:italic">   # domain_name, route53_zone_id, image, alarm_email</span></span>&#10;<span class="line"><span style="color:var(--code-function)">terraform</span><span style="color:var(--code-string)"> init</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-function)"> terraform</span><span style="color:var(--code-string)"> plan</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-function)"> terraform</span><span style="color:var(--code-string)"> apply</span></span></code></pre></div>

It creates a VPC across 3 zones (public, private and database subnets, one NAT gateway per zone), RDS PostgreSQL 16 Multi-AZ (KMS-encrypted, TLS required, 14 days of point-in-time recovery, Performance Insights, deletion protection), the ECS service (2 to 10 tasks at 1 vCPU and 2 GiB, CPU target tracking, a deployment circuit breaker that rolls back), an Application Load Balancer with HTTPS only (TLS 1.2 and 1.3, HTTP redirected) and its ACM certificate validated in Route 53, Secrets Manager entries for the database URL and the encryption key, VPC flow logs, and CloudWatch alarms for 5xx answers, p95 latency, healthy targets, running tasks, database CPU, storage, memory and connections, and failed background job runs, all sent to one SNS topic.

Each task migrates on start by default. To migrate as a separate step, set `migrate_on_start = false`: tasks then refuse to start on a database missing a migration, so apply a new image in two steps: `terraform apply -target=aws_ecs_task_definition.migrate`, run the `migrate_command` output (it waits and fails if the migration failed), then `terraform apply`. Extra settings go in `environment`; extra secrets (SMTP URL, signing key, licence key, AI keys) go in `secret_arns` as Secrets Manager ARNs. Keep the Terraform state in an encrypted backend: it holds the database password and the encryption key.

## Google Cloud with Terraform (Cloud Run)<a class="h-anchor" href="#google-cloud-with-terraform-cloud-run" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#google-cloud-with-terraform-cloud-run}
<div class="codeblock"><div class="code-head" data-pagefind-ignore=""><span class="label">Shell</span><button type="button" class="copy" aria-label="Copy Shell code">Copy</button></div><pre class="astro-code fullrevenue-neutral" style="background-color:var(--panel);color:var(--code-fg); overflow-x: auto;" tabindex="0" data-language="bash"><code><span class="line"><span style="color:var(--code-function)">cd</span><span style="color:var(--code-string)"> deploy/terraform/gcp</span></span>&#10;<span class="line"><span style="color:var(--code-function)">cp</span><span style="color:var(--code-string)"> terraform.tfvars.example</span><span style="color:var(--code-string)"> terraform.tfvars</span><span style="color:var(--code-comment);font-style:italic">   # project_id, region, image, alert_email</span></span>&#10;<span class="line"><span style="color:var(--code-function)">terraform</span><span style="color:var(--code-string)"> init</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-function)"> terraform</span><span style="color:var(--code-string)"> plan</span><span style="color:var(--code-punct)"> &#x26;&#x26;</span><span style="color:var(--code-function)"> terraform</span><span style="color:var(--code-string)"> apply</span></span></code></pre></div>

It creates a VPC and private services access, Cloud SQL for PostgreSQL 16 with regional availability (a standby in a second zone, automatic failover), private IP only, TLS required, backups with point-in-time recovery, Secret Manager entries, the Cloud Run service (2 to 10 instances, CPU always allocated so the background job runs between requests, direct VPC egress), a Cloud Run job for migrations, an uptime check of `/readyz` from several regions and alert policies for failed checks, 5xx answers, latency, database CPU and disk, and failed background job runs. Set `public_url` when you map a custom domain; without it the service's `run.app` address is used.

## Postgres<a class="h-anchor" href="#postgres" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#postgres}
- **Version 16 or later**, with a standby in another zone. Every write is in Postgres, so it is the part to make highly available; the replicas are stateless.
- **Connections:** replicas times `DATABASE_POOL_MAX`, plus a few for migrations. Ten replicas at 10 is 100.
- **Poolers:** connect directly, through RDS Proxy, or through PgBouncer in **session** mode. PgBouncer in transaction mode breaks the advisory locks.
- **Failover:** RDS and Cloud SQL keep the same address. During the minute or so of a failover, requests that need the database fail with 5xx and `/readyz` turns 503; the SDKs retry receipts that got a 5xx, and replicas reconnect by themselves.

## Upgrades without downtime<a class="h-anchor" href="#upgrades-without-downtime" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#upgrades-without-downtime}
Migrations run before the new version takes traffic, while the old version still serves requests. Releases keep each migration compatible with the version before it (add a column, ship, then remove the old one in a later release); the release notes say when an upgrade needs more. Then the platform replaces replicas one at a time, and each old replica drains before it exits. See [Upgrades](/docs/guides/upgrades) for backups and rolling back.

## How it is tested<a class="h-anchor" href="#how-it-is-tested" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#how-it-is-tested}
- Unit tests run two background job runs at once and check that each webhook, expiration and alert email happens once.
- A run on a real Postgres starts **three replicas at once** on an empty database, sends 300 Test Store purchases through a load balancer that health-checks `/readyz`, stops one replica with SIGTERM in the middle (it exits in about 1.5 seconds) and starts it again, forces 40 expirations and points a second webhook at a failing endpoint. It checks each migration ran once, all 300 purchases succeeded, every one of the 340 events reached the working webhook exactly once, the failing webhook's alert email went out once, and no two background job runs overlapped ([`scripts/e2e/cluster/run.ts`](https://github.com/fullappio/fullrevenue/blob/main/scripts/e2e/cluster/run.ts)).
- CI lints and renders the chart, validates it against Kubernetes 1.29 to 1.33, validates and lints both Terraform setups, and runs the image the way the chart does: a migration job first, then two non-root replicas on a read-only filesystem, one stopped with SIGTERM.

## Related<a class="h-anchor" href="#related" aria-label="Link to this section" data-pagefind-ignore="">#</a> {#related}
- [Self-hosting](/docs/guides/self-hosting)
- [Upgrades](/docs/guides/upgrades)
- [Backups](/docs/guides/backups)
- [Service level agreement](/docs/guides/sla)
- [Enterprise](/docs/guides/enterprise)
