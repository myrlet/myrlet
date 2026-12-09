#!/usr/bin/env bash
# Runtime smoke tests for the three published Docker targets.
# Invoked after a PR image is built and loaded into the local Docker daemon.

set -euo pipefail

target="${1:?usage: docker-smoke-test.sh <hub|worker|myrlet>}"
image="${IMAGE:?IMAGE must name the locally loaded image}"
container="myrlet-${target}-smoke-${GITHUB_RUN_ID:-local}"
home="$(mktemp -d)"

cleanup() {
  docker rm -f "$container" >/dev/null 2>&1 || true
  sudo rm -rf "$home"
}
trap cleanup EXIT

fail() {
  printf 'Docker smoke test failed for %s: %s\n' "$target" "$*" >&2
  docker logs "$container" >&2 2>/dev/null || true
  exit 1
}

prepare_home() {
  chmod 0700 "$home"
  sudo chown -R 10001:10001 "$home"
}

wait_for_health() {
  local port="$1"
  local response
  for _ in $(seq 1 60); do
    if response="$(curl -fsS --max-time 2 "http://127.0.0.1:${port}/v1/health" 2>/dev/null)" \
      && jq -e '.status == "ok"' >/dev/null <<<"$response"; then
      printf 'Hub health check passed on port %s\n' "$port"
      return 0
    fi
    if [[ "$(docker inspect --format '{{.State.Running}}' "$container" 2>/dev/null || true)" != "true" ]]; then
      fail "container exited before the Hub became healthy"
    fi
    sleep 1
  done
  fail "Hub did not become healthy on port ${port} within 60 seconds"
}

stop_cleanly() {
  docker stop --time 45 "$container" >/dev/null
  local exit_code
  exit_code="$(docker wait "$container")"
  [[ "$exit_code" == "0" ]] || fail "container exited with status ${exit_code} during shutdown"
  printf 'Container shutdown passed\n'
}

# Every target must contain a runnable CLI with its linked runtime dependencies.
docker run --rm --entrypoint /usr/local/bin/myrlet "$image" --help >/dev/null

case "$target" in
  hub)
    mkdir -p "$home/hub"
    printf 'bindAddr: 0.0.0.0:4140\n' > "$home/hub/hub.yaml"
    chmod 0700 "$home/hub"
    chmod 0600 "$home/hub/hub.yaml"
    prepare_home

    docker run --detach \
      --name "$container" \
      --publish 127.0.0.1:4140:4140 \
      --mount "type=bind,src=${home},dst=/var/lib/myrlet" \
      "$image" >/dev/null

    wait_for_health 4140
    stop_cleanly
    ;;

  worker)
    # The Worker image ships the Node.js runtime and resolves user-level
    # installs from the persistent home, so no deployment-specific PATH or
    # tool directory override is needed.
    docker run --rm --entrypoint sh "$image" -c '
      test "$HOME" = /var/lib/myrlet
      test "$MYRLET_HOME" = /var/lib/myrlet
      command -v node >/dev/null
      command -v npm >/dev/null
      case ":$PATH:" in *:/var/lib/myrlet/.local/bin:*) ;; *) exit 1 ;; esac
      node --version
      npm --version
    ' >/dev/null

    mkdir -p "$home/worker"
    cat > "$home/worker/worker.yaml" <<'YAML'
hub: http://127.0.0.1:4140
slots: 1
executors:
  - kind: process
YAML
    chmod 0700 "$home/worker"
    chmod 0600 "$home/worker/worker.yaml"
    prepare_home

    docker run --rm \
      --mount "type=bind,src=${home},dst=/var/lib/myrlet" \
      "$image" check-config
    ;;

  myrlet)
    prepare_home

    docker run --detach \
      --name "$container" \
      --publish 127.0.0.1:4141:4140 \
      --env MYRLET_WORKER_EXECUTION_BOUNDARY=shared \
      --mount "type=bind,src=${home},dst=/var/lib/myrlet" \
      "$image" >/dev/null

    wait_for_health 4141

    worker_approved=false
    for _ in $(seq 1 60); do
      if docker logs "$container" 2>&1 | grep -Eq 'local worker .* is approved'; then
        worker_approved=true
        break
      fi
      if [[ "$(docker inspect --format '{{.State.Running}}' "$container" 2>/dev/null || true)" != "true" ]]; then
        fail "All-in-One container exited before its local Worker was approved"
      fi
      sleep 1
    done
    [[ "$worker_approved" == "true" ]] || fail "local Worker did not connect and become approved within 60 seconds"
    printf 'All-in-One local Worker pairing and approval passed\n'
    stop_cleanly
    ;;

  *)
    fail "unknown target '${target}'"
    ;;
esac
