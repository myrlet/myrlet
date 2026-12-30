#!/usr/bin/env bash
#
# All-in-one Myrlet entrypoint for `ghcr.io/myrlet/myrlet`.
# Its image-level startup, Worker pairing/approval, and shutdown path are exercised by
# the host-side PR smoke test in `.github/scripts/docker-smoke-test.sh`.
#
# One container runs the Hub (with the built-in Web UI), auto-pairs a local
# Worker on first boot, and supervises both daemons until one of them exits or
# the container is asked to stop:
#
#   /usr/bin/tini -- /usr/local/bin/myrlet-start
#
# The local Worker is identified by the `workerId` its pairing reported. This
# entrypoint approves and applies configuration for that one Worker only, while
# leaving the Hub's Security & Trust policies untouched, so any other Worker
# enrolled with the same Hub stays subject to the configured rules.
#
# Runs as root with `MYRLET_HOME` pointing at a private data root. Root is the
# Hub Local Root identity: this script bootstraps one Admin CLI credential for
# itself over the Hub-local socket, keeps that credential root-owned (`0600`) so
# the Worker/Harness UID cannot read it, and starts the Hub and Worker as UID
# 10001. `tini` is PID 1, so this script can forward signals and reap both
# children instead of orphaning them.
#
# Environment:
#   MYRLET_HOME          data root (default: /var/lib/myrlet)
#   MYRLET_ADMIN_HOME    root-only CLI home holding this entrypoint's Admin credential
#                        (default: /var/lib/myrlet-operator); never the shared data root
#   MYRLET_WORKER_EXECUTION_BOUNDARY
#                        required to be exactly `shared`: this image always gives its Hub
#                        and local Worker one data root, and the Worker refuses that layout
#                        without the operator's explicit risk acceptance
#   MYRLET_HUB_BIN, MYRLET_WORKER_BIN, MYRLET_CLI_BIN
#                        optional binary paths; default to the image layout, and let an
#                        integration test run this exact script against freshly built
#                        binaries instead of the baked-in ones.
#
# The Hub's listen address is configuration, so it lives in `hub/hub.yaml` alone — never in
# an environment variable. On first boot with no mounted `hub/hub.yaml`, this script writes
# a default one (`bindAddr: 0.0.0.0:4140`). When one is already present (an operator mount,
# or the test that chose the port by writing it), the script reads the port from it. The
# local Worker always reaches the Hub over `127.0.0.1:<port>`.

set -euo pipefail

readonly HUB_BIN="${MYRLET_HUB_BIN:-/usr/local/bin/hub}"
readonly WORKER_BIN="${MYRLET_WORKER_BIN:-/usr/local/bin/worker}"
readonly CLI_BIN="${MYRLET_CLI_BIN:-/usr/local/bin/myrlet}"
readonly READY_TIMEOUT_SECONDS=30
# The unprivileged identity Hub, Worker, and Harnesses run as.
readonly SERVICE_UID=10001
readonly SERVICE_GID=10001

# Run one command as the service identity. `setpriv` is util-linux, which the image
# provides; keeping Hub and Worker off root preserves the documented image boundary.
# Outside the image (an integration test run by an ordinary user) there is no root to
# drop from, so the command runs as the invoking user.
#
# This is the only way the entrypoint writes or configures anything inside the shared
# service data root: as root, a write or chown through a service-controlled path would let
# the service user redirect it, so service-data initialization runs under this identity.
# Launch the executable directly. A backgrounded shell function would make $! name
# a wrapper and leave the actual daemon alive after the shutdown trap reaps it.
if [ "$(id -u)" -eq 0 ]; then
  service=(setpriv --reuid="$SERVICE_UID" --regid="$SERVICE_GID" --clear-groups)
else
  service=(env)
fi

# Run one command as the invoking (service) user, failing closed rather than escalating.
is_root() { [ "$(id -u)" -eq 0 ]; }

# Refuse a managed path that is a symlink, so a configuration write or bind-mount cannot be
# redirected outside the intended directory. An existing non-directory is refused too.
refuse_symlinked_dir() {
  local path="$1"
  if [ -L "$path" ]; then
    die "refusing to use ${path}: it is a symlink; the entrypoint only writes real directories under MYRLET_HOME."
  fi
  if [ -e "$path" ] && [ ! -d "$path" ]; then
    die "refusing to use ${path}: it exists and is not a directory."
  fi
}

log() { printf 'myrlet-start: %s\n' "$*" >&2; }
die() {
  printf 'myrlet-start: error: %s\n' "$*" >&2
  exit 1
}

hub_pid=""
worker_pid=""
shutting_down=0
# Identity of the Worker this entrypoint enrolled. Empty until pairing establishes it.
local_worker_id=""

# --- Shutdown ---------------------------------------------------------------
# Forward SIGTERM to the Worker first (it drains in-flight deliveries), then to
# the Hub (it drains requests and flushes SQLite), wait for both, and exit 0 so
# `docker stop` is reported as a clean shutdown.
shutdown() {
  set +e
  shutting_down=1
  trap '' SIGTERM SIGINT
  log "shutdown signal received; stopping the local worker and hub"
  if [ -n "$worker_pid" ] && kill -0 "$worker_pid" 2>/dev/null; then
    kill -TERM "$worker_pid" 2>/dev/null
  fi
  if [ -n "$hub_pid" ] && kill -0 "$hub_pid" 2>/dev/null; then
    kill -TERM "$hub_pid" 2>/dev/null
  fi
  if [ -n "$worker_pid" ]; then
    wait "$worker_pid" 2>/dev/null
  fi
  if [ -n "$hub_pid" ]; then
    wait "$hub_pid" 2>/dev/null
  fi
  exit 0
}
trap shutdown SIGTERM SIGINT

# --- Configuration ----------------------------------------------------------
if [ -n "${MYRLET_ADMIN_TOKEN:-}" ]; then
  die "MYRLET_ADMIN_TOKEN must not be set on this image; the entrypoint bootstraps its own revocable Admin credential over Hub Local Root."
fi

# This entrypoint invokes `myrlet` with its own Admin home and loopback Hub URL. Clear
# Worker/Harness CLI selectors inherited from a launching environment so they cannot
# redirect those calls, disable the Admin lookup, or fail while loading an unrelated CA
# bundle for the loopback HTTP connection.
unset MYRLET_CREDENTIAL_MODE MYRLET_HUB_URL MYRLET_HUB_CA_FILE

MYRLET_HOME="${MYRLET_HOME:-/var/lib/myrlet}"
export MYRLET_HOME

# This entrypoint's Admin CLI credential lives in a root-only home, never in the shared
# data root that the Worker and every Harness can write. Hub Local Root is reached by
# passing the Hub's MYRLET_HOME to the explicit `--local` calls below; the credential
# file itself stays out of any directory the service user can replace.
MYRLET_ADMIN_HOME="${MYRLET_ADMIN_HOME:-/var/lib/myrlet-operator}"
export MYRLET_ADMIN_HOME
# Root does exactly one privileged data-root step: create the service data root itself
# (0700, owned by the service identity) when it is absent. Every directory and file beneath
# it is then created by the service identity, never by root, so no privileged write or chown
# ever follows a path the service user can replace. The operator's own files (a mounted
# hub.yaml or worker.yaml) are never owned or chmod-ed.
if is_root; then
  [ -e "$MYRLET_HOME" ] || install -d -m 0700 -o "$SERVICE_UID" -g "$SERVICE_GID" "$MYRLET_HOME"
  # The private Admin credential home is root-owned and lives outside the shared data root.
  install -d -m 0700 -o 0 -g 0 "$MYRLET_ADMIN_HOME"
else
  # An unprivileged test run has no second identity to protect; keep the home private to
  # the invoking user instead.
  install -d -m 0700 "$MYRLET_ADMIN_HOME"
fi

# This image always gives its Hub and its local Worker one `MYRLET_HOME`, so the Worker's
# execution-boundary guard needs the operator's explicit risk acceptance. Never substitute it
# here: an unset or empty value is refused before any daemon starts, exactly as a standalone
# Worker on a shared data root would be.
if [ -z "${MYRLET_WORKER_EXECUTION_BOUNDARY:-}" ]; then
  die "MYRLET_WORKER_EXECUTION_BOUNDARY must be set to \`shared\` because this image gives the Hub and its local Worker one MYRLET_HOME. The Worker refuses that shared data root without explicit risk acceptance; run the Hub and Worker separately for untrusted Harnesses."
fi
if [ "$MYRLET_WORKER_EXECUTION_BOUNDARY" != "shared" ]; then
  die "MYRLET_WORKER_EXECUTION_BOUNDARY must be exactly \`shared\` (got '${MYRLET_WORKER_EXECUTION_BOUNDARY}'); only a shared data root is possible in this image."
fi
export MYRLET_WORKER_EXECUTION_BOUNDARY

# The Hub reads bindAddr from `hub/hub.yaml` alone (environment variables never override
# it). Write a default file only when none is mounted; otherwise read the port the operator
# (or the integration test) configured. The local Worker and CLI talk to the loopback side
# of that same port.
hub_dir="${MYRLET_HOME}/hub"
hub_config="${hub_dir}/hub.yaml"
worker_dir="${MYRLET_HOME}/worker"
worker_credentials="${worker_dir}/credentials.json"
worker_config="${worker_dir}/worker.yaml"
# The Hub's state subtree and default configuration are created by the service identity.
refuse_symlinked_dir "$hub_dir"
refuse_symlinked_dir "$worker_dir"
"${service[@]}" install -d -m 0700 "$hub_dir"
if [ ! -f "$hub_config" ]; then
  log "no hub configuration at ${hub_config}; writing the default bindAddr 0.0.0.0:4140"
  "${service[@]}" sh -c 'umask 077 && printf "bindAddr: 0.0.0.0:4140\n" > "$1"' _ "$hub_config"
fi
if [ ! -r "$hub_config" ]; then
  die "cannot read the hub configuration at ${hub_config}."
fi
bind_addr="$(sed -n 's/^bindAddr:[[:space:]]*//p' "$hub_config" | head -n 1)"
# Strip quotes and any trailing whitespace/CR so the port check sees the bare value.
bind_addr="${bind_addr#"${bind_addr%%[![:space:]]*}"}"
bind_addr="${bind_addr%"${bind_addr##*[![:space:]]}"}"
bind_addr="${bind_addr#\"}"
bind_addr="${bind_addr%\"}"
bind_addr="${bind_addr#\'}"
bind_addr="${bind_addr%\'}"
if [ -z "$bind_addr" ]; then
  # The Hub itself defaults to 127.0.0.1:4140 when the key is absent.
  bind_addr="127.0.0.1:4140"
fi
port="${bind_addr##*:}"
case "$port" in
  '' | *[!0-9]*) die "hub.yaml bindAddr must look like <host>:<port> (got '$bind_addr')." ;;
esac
local_hub_url="http://127.0.0.1:${port}"

# --- Hub --------------------------------------------------------------------
log "starting hub on ${bind_addr} (MYRLET_HOME=${MYRLET_HOME})"
"${service[@]}" "$HUB_BIN" &
hub_pid=$!

# Bootstrap this entrypoint's own Admin CLI credential.
#
# The Hub starts with no Admin credential at all. The entrypoint holds Hub Local
# Root by being the OS administrator on this host: it asks Local Root to issue one
# per-device Admin CLI credential, prints it once, and stores it in the root-only
# Admin home. Hub and Worker (UID 10001) cannot read that file, and no Admin
# credential is ever passed through the environment.
login_log="${MYRLET_ADMIN_HOME}/.entrypoint-login.log"

# Whether the Hub answers an unauthenticated HTTP request on its loopback port.
# Bash's /dev/tcp keeps this probe dependency-free, since the image ships no curl.
hub_is_answering() {
  local response
  response="$(
    {
      exec 3<>"/dev/tcp/127.0.0.1/${port}" &&
        printf 'GET /v1/health HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n' >&3 &&
        head -c 12 <&3
      exec 3<&- 3>&-
    } 2>/dev/null
  )"
  case "$response" in
    "HTTP/1.1 200"* | "HTTP/1.0 200"*) return 0 ;;
    *) return 1 ;;
  esac
}

# Issue one per-device Admin CLI credential over Local Root and store it in the
# root-only Admin home. The secret never appears on a command line or in the
# entrypoint log; the CLI writes `credentials.json` atomically at mode 0600.
bootstrap_admin() {
  rm -f "${MYRLET_ADMIN_HOME}/credentials.json"
  local output
  if ! output="$(MYRLET_HOME="$MYRLET_HOME" MYRLET_HUB_URL="$local_hub_url" \
    "$CLI_BIN" --json create credential --local 2>"$login_log")"; then
    return 1
  fi
  local credential_id credential
  credential_id="$(printf '%s' "$output" | sed -n 's/.*"credentialId"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  credential="$(printf '%s' "$output" | sed -n 's/.*"credential"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  if [ -z "$credential_id" ] || [ -z "$credential" ]; then
    rm -f "$login_log"
    return 1
  fi
  if ! printf '%s\n' "$credential" | \
    MYRLET_HOME="$MYRLET_ADMIN_HOME" MYRLET_HUB_URL="$local_hub_url" \
    "$CLI_BIN" login --credential-id "$credential_id" >/dev/null 2>&1; then
    rm -f "$login_log"
    return 1
  fi
  rm -f "$login_log"
  [ -f "${MYRLET_ADMIN_HOME}/credentials.json" ] || return 1
  chmod 0600 "${MYRLET_ADMIN_HOME}/credentials.json"
  return 0
}

waited=0
ready=0
while [ "$waited" -lt "$READY_TIMEOUT_SECONDS" ]; do
  if ! kill -0 "$hub_pid" 2>/dev/null; then
    if wait "$hub_pid"; then
      hub_status=0
    else
      hub_status=$?
    fi
    die "the hub exited during startup with status ${hub_status}."
  fi
  # Configuration exists (the fixture preseeded it, or a previous boot stored it) and the
  # Hub answers HTTP, so no new credential is required on this start. Otherwise Local
  # Root issues and stores the first Admin CLI credential.
  if hub_is_answering \
    && { [ -f "${MYRLET_ADMIN_HOME}/credentials.json" ] || bootstrap_admin; }; then
    ready=1
    break
  fi
  sleep 1
  waited=$((waited + 1))
done
if [ "$ready" -ne 1 ]; then
  die "the hub did not answer at ${local_hub_url} within ${READY_TIMEOUT_SECONDS}s."
fi
log "hub is ready at ${local_hub_url}"

# --- Auto-pair the local Worker (first boot only) ---------------------------
# Trust stays exactly as the Hub is configured: this entrypoint never edits the
# Security & Trust policies, so any other Worker enrolled with the same Hub keeps
# whatever approval and review rules the operator set. Instead it approves and
# applies configuration for this one local Worker, identified by the `workerId`
# bound in this image's credential file — never by position in `list workers`.
if [ ! -f "$worker_credentials" ]; then
  log "no worker credentials in ${worker_credentials}; enrolling a local worker"
  if ! enroll_json="$(MYRLET_HOME="$MYRLET_ADMIN_HOME" MYRLET_HUB_URL="$local_hub_url" \
    "$CLI_BIN" --json enroll)"; then
    die "enroll failed against ${local_hub_url}."
  fi
  # POSIX sed only: the image ships no Python and no jq.
  code="$(printf '%s' "$enroll_json" | sed -n 's/.*"enrollmentCode"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')"
  if [ -z "$code" ]; then
    die "could not extract an enrollmentCode from the Hub response: ${enroll_json}"
  fi
  # `myrlet pair` writes the Hub-assigned identity to credentials.json.
  "${service[@]}" install -d -m 0700 "$worker_dir"
  if ! pair_out="$(printf '%s\n' "$code" | "${service[@]}" "$CLI_BIN" pair --hub-url "$local_hub_url" 2>&1)"; then
    die "pairing the local worker failed: ${pair_out}"
  fi
  log "$pair_out"
fi

# --- Resolve the local Worker identity (both fresh install and restart) -----
# The credential binding this image wrote is the authoritative, restart-stable local
# identity. Resolving it here — not only inside the first-boot branch — is what lets a
# restarted container converge its own Worker. It is read from the local file, never
# inferred from `list workers` order.
if [ ! -f "$worker_credentials" ]; then
  die "no worker credentials at ${worker_credentials}; the local worker was never paired"
fi
local_worker_id="$(sed -n 's/.*"workerId"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$worker_credentials" | head -n 1)"
# A canonical Worker ID is exactly 16 uppercase Crockford Base32 characters.
if ! printf '%s' "$local_worker_id" | grep -Eq '^[0-9A-HJKMNP-TV-Z]{16}$'; then
  die "could not resolve the local worker identity from ${worker_credentials} (got '${local_worker_id}')"
fi
log "local worker identity ${local_worker_id}"

# --- Default Worker configuration (first boot only) -------------------------
# Field names mirror `crates/worker/src/config.rs` (`hub`, `slots`, `capabilities`,
# `executors`, `kind`, `path`, `args`). `worker.yaml` must stay owner-only
# (`0600`), hence the explicit `umask 077` around the write.
if [ ! -f "$worker_config" ]; then
  log "writing default worker configuration to ${worker_config}"
  "${service[@]}" install -d -m 0700 "$worker_dir"
  # The default configuration is generated into a private service-owned temp file, then
  # renamed into place. The quoted heredoc keeps the demo executor's shell verbatim, and the
  # Hub URL is substituted afterwards so the body is not re-expanded by this shell.
  worker_config_tmp="${worker_dir}/.worker.yaml.tmp.$$"
  "${service[@]}" sh -c 'umask 077 && cat > "$1"' _ "$worker_config_tmp" <<'WORKER_YAML'
hub: __HUB_URL__
slots: 2
capabilities: [shell]
executors:
  - kind: process
    path: /bin/sh
    args:
      - "-c"
      - |
        # Demo Harness: take the Task ID from the startup prompt, read the Progress path
        # from the one-call `myrlet context`, write one complete report with an honest
        # `done` step, ask the Worker to relay it, and exit. The process ending is what
        # completes handling, so this fixture writes no Result and never calls done.
        umask 077
        cli="${MYRLET_CLI_BIN:-myrlet}"
        task=""
        while IFS= read -r line; do
          case "$line" in
            'Run myrlet context '*) task="${line#Run myrlet context }"; task="${task%.}" ;;
          esac
        done
        progress=""
        if [ -n "$task" ]; then
          progress="$("$cli" context "$task" | sed -n 's/^Progress file: //p' | tail -n 1)"
        fi
        if [ -n "$task" ] && [ -n "$progress" ]; then
          printf '{"progress":[{"index":1,"title":"Handled by the local shell executor","status":"done","estimateMin":1}]}\n' >"$progress"
          "$cli" progress "$task" >&2 || echo "demo harness: progress sync was not confirmed" >&2
        fi
WORKER_YAML
  # Substitute the Hub URL and rename into place under the service umask, so the final
  # worker.yaml stays `0600` (a separate write would reset the mode).
  "${service[@]}" sh -c 'set -e; umask 077; f="$1"; u="$2"; tmp="$f.sub"; sed "s|__HUB_URL__|$u|g" "$f" > "$tmp"; mv -f "$tmp" "$f"; mv -f "$f" "$3"' _ "$worker_config_tmp" "$local_hub_url" "$worker_config"
fi

# Fail fast on a user-mounted, invalid `worker.yaml` instead of crash-looping
# the daemon after the Hub is already up.
log "validating worker configuration"
"${service[@]}" "$CLI_BIN" check config

# --- Worker -----------------------------------------------------------------
log "starting worker"
# The Worker never receives an Admin credential: its environment carries only
# MYRLET_HOME, and the entrypoint's credential file is root-owned `0600`.
"${service[@]}" "$WORKER_BIN" &
worker_pid=$!

# --- Approve this Worker only -----------------------------------------------
# The Hub stores the latest reported inventory from `worker.hello`; approval is the
# only gate before it may claim. Repeating approval is harmless, so a container
# restart re-converges without touching the Hub's policies or any other Worker.
local_worker_admin() {
  MYRLET_HOME="$MYRLET_ADMIN_HOME" MYRLET_HUB_URL="$local_hub_url" "$CLI_BIN" --json "$@"
}

converge_local_worker() {
  local show approval
  if ! show="$(local_worker_admin show "worker:$local_worker_id")"; then
    return 1
  fi
  approval="$(printf '%s' "$show" | sed -n 's/.*"approval"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  # Wait until the Worker has connected and reported at least one inventory. A present
  # `"inventory": null` is the pre-connection placeholder, not a report.
  if ! printf '%s' "$show" | grep -Eq '"inventory"[[:space:]]*:[[:space:]]*\{'; then
    return 1
  fi
  if [ "$approval" != "approved" ]; then
    if ! local_worker_admin approve "worker:$local_worker_id" >/dev/null 2>&1; then
      return 1
    fi
    log "approved the local worker (approval is required by this Hub)"
  fi
  return 0
}

waited=0
converged=0
while [ "$waited" -lt "$READY_TIMEOUT_SECONDS" ]; do
  if ! kill -0 "$worker_pid" 2>/dev/null; then
    die "the local worker exited during startup."
  fi
  if converge_local_worker; then
    converged=1
    break
  fi
  sleep 1
  waited=$((waited + 1))
done
if [ "$converged" -eq 1 ]; then
  log "local worker ${local_worker_id} is approved"
else
  log "warning: could not approve the local worker ${local_worker_id} within ${READY_TIMEOUT_SECONDS}s; it stays subject to the Hub's policies until the next restart"
fi

# --- Supervise --------------------------------------------------------------
log "myrlet is running (hub pid ${hub_pid}, worker pid ${worker_pid})"
# Wait for whichever daemon exits first (bash 4.3+, which the image provides). The guard is
# disabled for this one command so a nonzero status is captured rather than ending the
# script before the cleanup below runs.
status=0
wait -n "$hub_pid" "$worker_pid" || status=$?

# A shutdown signal already stopped both daemons; exit cleanly.
if [ "$shutting_down" -eq 1 ]; then
  exit 0
fi

# One daemon died: stop and reap the other so the unit never runs half-alive, then report
# the failure so the container restarts as a unit.
log "a Myrlet daemon exited unexpectedly (status ${status}); stopping the other"
set +e
if kill -0 "$worker_pid" 2>/dev/null; then
  kill -TERM "$worker_pid" 2>/dev/null
fi
if kill -0 "$hub_pid" 2>/dev/null; then
  kill -TERM "$hub_pid" 2>/dev/null
fi
wait "$worker_pid" 2>/dev/null
wait "$hub_pid" 2>/dev/null
if [ "$status" -eq 0 ]; then
  status=1
fi
exit "$status"
